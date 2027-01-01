//! The command line, and the files with the same settings.
use super::*;
use bu_inet::Family;
use bu_locale::charset::Charset;
use line::{Protocol, Security};
use std::cell::{OnceCell, RefCell, RefMut};

pub(super) const HELP: &str = include_str!("help.txt");
pub(super) fn usage_line() -> String {
    tr!("Usage: %s [OPTION]... [URL]...\n", "wget")
}

/// What an option takes.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// On, or a value of on or off. --no-NAME turns it off.
    Flag,
    Value,
    /// This one value, for a name such as --no-parent.
    Fixed(&'static str),
    /// A value only after an equals sign.
    Maybe,
}
use Kind::{Fixed, Flag, Maybe, Value};

/// The long name, the letter, the kind, and the setting. The order is that of
/// the names in a message about an ambiguous one.
const TABLE: &[(&str, &str, Kind, &str)] = &[
    ("accept", "A", Value, "accept"),
    ("accept-regex", "", Value, "acceptregex"),
    ("adjust-extension", "E", Flag, "adjustextension"),
    ("append-output", "a", Value, "appendoutput"),
    ("ask-password", "", Flag, "askpassword"),
    ("auth-no-challenge", "", Flag, "authnochallenge"),
    ("background", "b", Flag, "background"),
    ("backup-converted", "K", Flag, "backupconverted"),
    ("backups", "", Maybe, "backups"),
    ("base", "B", Value, "base"),
    ("bind-address", "", Value, "bindaddress"),
    ("body-data", "", Value, "bodydata"),
    ("body-file", "", Value, "bodyfile"),
    ("ca-certificate", "", Value, "cacertificate"),
    ("ca-directory", "", Value, "cadirectory"),
    ("cache", "", Flag, "cache"),
    ("certificate", "", Value, "certificate"),
    ("certificate-type", "", Value, "certificatetype"),
    ("check-certificate", "", Flag, "checkcertificate"),
    ("clobber", "", Fixed("0"), "noclobber"),
    ("compression", "", Value, "compression"),
    ("config", "", Value, "config"),
    ("connect-timeout", "", Value, "connecttimeout"),
    ("continue", "c", Flag, "continue"),
    ("convert-file-only", "", Flag, "convertfileonly"),
    ("convert-links", "k", Flag, "convertlinks"),
    ("content-disposition", "", Flag, "contentdisposition"),
    ("content-on-error", "", Flag, "contentonerror"),
    ("cookies", "", Flag, "cookies"),
    ("crl-file", "", Value, "crlfile"),
    ("cut-dirs", "", Value, "cutdirs"),
    ("ciphers", "", Value, "ciphers"),
    ("debug", "d", Flag, "debug"),
    ("default-page", "", Value, "defaultpage"),
    ("delete-after", "", Flag, "deleteafter"),
    ("directories", "", Flag, "dirstruct"),
    ("directory-prefix", "P", Value, "dirprefix"),
    ("dns-cache", "", Flag, "dnscache"),
    ("dns-timeout", "", Value, "dnstimeout"),
    ("domains", "D", Value, "domains"),
    ("dont-remove-listing", "", Fixed("0"), "removelisting"),
    ("dot-style", "", Value, "dotstyle"),
    ("egd-file", "", Value, "egdfile"),
    ("exclude-directories", "X", Value, "excludedirectories"),
    ("exclude-domains", "", Value, "excludedomains"),
    ("execute", "e", Value, "execute"),
    ("follow-ftp", "", Flag, "followftp"),
    ("follow-tags", "", Value, "followtags"),
    ("force-directories", "x", Flag, "dirstruct"),
    ("force-html", "F", Flag, "forcehtml"),
    ("ftp-password", "", Value, "ftppassword"),
    ("ftp-user", "", Value, "ftpuser"),
    (
        "ftps-clear-data-connection",
        "",
        Flag,
        "ftpscleardataconnection",
    ),
    ("ftps-fallback-to-ftp", "", Flag, "ftpsfallbacktoftp"),
    ("ftps-implicit", "", Flag, "ftpsimplicit"),
    ("ftps-resume-ssl", "", Flag, "ftpsresumessl"),
    ("glob", "", Flag, "glob"),
    ("header", "", Value, "header"),
    ("help", "h", Fixed(""), "help"),
    ("host-directories", "", Flag, "addhostdir"),
    ("hsts", "", Flag, "hsts"),
    ("hsts-file", "", Value, "hstsfile"),
    ("html-extension", "", Flag, "adjustextension"),
    ("htmlify", "", Flag, "htmlify"),
    ("http-keep-alive", "", Flag, "httpkeepalive"),
    ("http-passwd", "", Value, "httppassword"),
    ("http-password", "", Value, "httppassword"),
    ("http-user", "", Value, "httpuser"),
    ("https-only", "", Flag, "httpsonly"),
    ("ignore-case", "", Flag, "ignorecase"),
    ("ignore-length", "", Flag, "ignorelength"),
    ("ignore-tags", "", Value, "ignoretags"),
    ("include-directories", "I", Value, "includedirectories"),
    ("inet4-only", "4", Flag, "inet4only"),
    ("inet6-only", "6", Flag, "inet6only"),
    ("input-file", "i", Value, "input"),
    ("iri", "", Flag, "iri"),
    ("if-modified-since", "", Flag, "ifmodifiedsince"),
    ("keep-badhash", "", Flag, "keepbadhash"),
    ("keep-session-cookies", "", Flag, "keepsessioncookies"),
    ("level", "l", Value, "reclevel"),
    ("limit-rate", "", Value, "limitrate"),
    ("load-cookies", "", Value, "loadcookies"),
    ("local-encoding", "", Value, "localencoding"),
    ("max-redirect", "", Value, "maxredirect"),
    ("method", "", Value, "method"),
    ("mirror", "m", Flag, "mirror"),
    ("netrc", "", Flag, "netrc"),
    ("no-clobber", "nc", Fixed("1"), "noclobber"),
    ("no-config", "", Fixed("1"), "noconfig"),
    ("no-directories", "nd", Fixed("0"), "dirstruct"),
    ("no-host-directories", "nH", Fixed("0"), "addhostdir"),
    ("no-parent", "np", Fixed("1"), "noparent"),
    ("no-verbose", "nv", Fixed("0"), "verbose"),
    ("output-document", "O", Value, "outputdocument"),
    ("output-file", "o", Value, "logfile"),
    ("page-requisites", "p", Flag, "pagerequisites"),
    ("parent", "", Fixed("0"), "noparent"),
    ("passive-ftp", "", Flag, "passiveftp"),
    ("password", "", Value, "password"),
    ("pinnedpubkey", "", Value, "pinnedpubkey"),
    ("post-data", "", Value, "postdata"),
    ("post-file", "", Value, "postfile"),
    ("prefer-family", "", Value, "preferfamily"),
    ("preserve-permissions", "", Flag, "preservepermissions"),
    ("private-key", "", Value, "privatekey"),
    ("private-key-type", "", Value, "privatekeytype"),
    ("progress", "", Value, "progress"),
    ("protocol-directories", "", Flag, "protocoldirectories"),
    ("proxy", "", Flag, "useproxy"),
    ("proxy__compat", "Y", Value, "useproxy"),
    ("proxy-passwd", "", Value, "proxypassword"),
    ("proxy-password", "", Value, "proxypassword"),
    ("proxy-user", "", Value, "proxyuser"),
    ("quiet", "q", Flag, "quiet"),
    ("quota", "Q", Value, "quota"),
    ("rejected-log", "", Value, "rejectedlog"),
    ("random-file", "", Value, "randomfile"),
    ("random-wait", "", Flag, "randomwait"),
    ("read-timeout", "", Value, "readtimeout"),
    ("recursive", "r", Flag, "recursive"),
    ("referer", "", Value, "referer"),
    ("regex-type", "", Value, "regextype"),
    ("reject", "R", Value, "reject"),
    ("reject-regex", "", Value, "rejectregex"),
    ("relative", "L", Flag, "relativeonly"),
    ("remote-encoding", "", Value, "remoteencoding"),
    ("remove-listing", "", Flag, "removelisting"),
    ("report-speed", "", Value, "reportspeed"),
    ("restrict-file-names", "", Value, "restrictfilenames"),
    ("retr-symlinks", "", Flag, "retrsymlinks"),
    ("retry-connrefused", "", Flag, "retryconnrefused"),
    ("retry-on-host-error", "", Flag, "retryonhosterror"),
    ("retry-on-http-error", "", Value, "retryonhttperror"),
    ("show-progress", "", Flag, "showprogress"),
    ("save-cookies", "", Value, "savecookies"),
    ("save-headers", "", Flag, "saveheaders"),
    ("secure-protocol", "", Value, "secureprotocol"),
    ("server-response", "S", Flag, "serverresponse"),
    ("span-hosts", "H", Flag, "spanhosts"),
    ("spider", "", Flag, "spider"),
    ("start-pos", "", Value, "startpos"),
    ("strict-comments", "", Flag, "strictcomments"),
    ("timeout", "T", Value, "timeout"),
    ("timestamping", "N", Flag, "timestamping"),
    ("tries", "t", Value, "tries"),
    ("trust-server-names", "", Flag, "trustservernames"),
    ("unlink", "", Flag, "unlink"),
    ("use-askpass", "", Value, "useaskpass"),
    ("use-server-timestamps", "", Flag, "useservertimestamps"),
    ("user", "", Value, "user"),
    ("user-agent", "U", Value, "useragent"),
    ("verbose", "v", Flag, "verbose"),
    ("version", "V", Fixed(""), "version"),
    ("wait", "w", Value, "wait"),
    ("waitretry", "", Value, "waitretry"),
    ("warc-cdx", "", Flag, "warccdx"),
    ("warc-compression", "", Flag, "warccompression"),
    ("warc-dedup", "", Value, "warccdxdedup"),
    ("warc-digests", "", Flag, "warcdigests"),
    ("warc-file", "", Value, "warcfile"),
    ("warc-header", "", Value, "warcheader"),
    ("warc-keep-log", "", Flag, "warckeeplog"),
    ("warc-max-size", "", Value, "warcmaxsize"),
    ("warc-tempdir", "", Value, "warctempdir"),
    ("xattr", "", Flag, "xattr"),
];
/// Settings without an option of their own.
const MORE_SETTINGS: &[&str] = &[
    "dotbytes",
    "dotsinline",
    "dotspacing",
    "ftpproxy",
    "httpproxy",
    "httpsproxy",
    "login",
    "noproxy",
    "passwd",
    "robots",
    "timestamping",
];

#[derive(Default)]
pub(super) struct Options {
    pub output: Option<OsString>,
    pub input: Option<OsString>,
    /// --force-html, and --base for the links of an input file.
    pub html: bool,
    pub base: Option<OsString>,
    pub quiet: bool,
    /// -d: the text of requests and replies, and why links are left out.
    pub debug: bool,
    /// -nv: a line for each file, and nothing more.
    pub terse: bool,
    /// Verbose by an option or a line of a .wgetrc file, which -q cannot go with.
    pub verbose: bool,
    pub background: bool,
    pub resume: bool,
    pub start: Option<u64>,
    pub recursive: bool,
    pub no_parent: bool,
    pub timestamp: bool,
    /// --no-if-modified-since and --no-use-server-timestamps.
    pub no_since: bool,
    pub no_times: bool,
    pub spider: bool,
    pub security: Security,
    pub show: bool,
    pub progress: progress::Style,
    /// Link depth. The default is five, and 0 means unlimited.
    pub level: Option<usize>,
    /// Bytes, or 0 for unlimited.
    pub quota: u64,
    pub user: Option<OsString>,
    pub password: Option<OsString>,
    /// --ask-password, and the program of --use-askpass.
    pub ask_password: bool,
    pub ask_program: Option<OsString>,
    pub http_user: Option<OsString>,
    pub http_password: Option<OsString>,
    pub ftp_user: Option<OsString>,
    pub ftp_password: Option<OsString>,
    pub no_netrc: bool,
    pub netrc: OnceCell<Vec<netrc::Entry>>,
    /// Send the login with the first request.
    pub eager: bool,
    /// The body of a POST, given inline or named as a file.
    pub post_data: Option<OsString>,
    pub post_file: Option<OsString>,
    /// The verb of --method, with its body.
    pub method: Option<Vec<u8>>,
    pub body_data: Option<OsString>,
    pub body_file: Option<OsString>,
    pub headers: Vec<(Vec<u8>, Vec<u8>)>,
    pub save_headers: bool,
    pub ignore_length: bool,
    pub content_on_error: bool,
    pub agent: Option<OsString>,
    pub referer: Option<OsString>,
    pub fresh: bool,
    pub decode: bool,
    pub prefix: Option<OsString>,
    /// Some(true) for -x, and Some(false) for -nd.
    pub directories: Option<bool>,
    pub no_host: bool,
    pub scheme_directory: bool,
    pub cut: usize,
    pub names: names::Style,
    /// Host names and text keep their bytes.
    pub no_iri: bool,
    /// --remote-encoding.
    pub remote_letters: Option<Charset>,
    pub asked: names::Asked,
    pub listing: target::Listing,
    pub accept: Vec<Vec<u8>>,
    pub reject: Vec<Vec<u8>>,
    pub accept_pattern: Option<OsString>,
    pub reject_pattern: Option<OsString>,
    pub perl: bool,
    pub accept_regex: Option<spider::Pattern>,
    pub reject_regex: Option<spider::Pattern>,
    pub ignore_case: bool,
    pub include: Vec<Vec<u8>>,
    pub exclude: Vec<Vec<u8>>,
    pub span: bool,
    pub domains: Vec<Vec<u8>>,
    pub other_domains: Vec<Vec<u8>>,
    pub relative: bool,
    pub follow_ftp: bool,
    pub https_only: bool,
    pub follow_tags: Vec<Vec<u8>>,
    pub ignore_tags: Vec<Vec<u8>>,
    pub strict_comments: bool,
    pub no_robots: bool,
    pub rejected_log: Option<OsString>,
    pub requisites: bool,
    pub convert: bool,
    /// --convert-file-only.
    pub convert_name: bool,
    pub backup: bool,
    pub adjust: bool,
    pub delete: bool,
    pub backups: u32,
    pub unlink: bool,
    pub xattr: bool,
    pub no_clobber: bool,
    pub given_name: bool,
    pub last_name: bool,
    pub redirects: Option<usize>,
    /// Both -4 and -6 are an error.
    pub families: (bool, bool),
    pub family: Family,
    pub bind: Option<OsString>,
    /// --no-http-keep-alive.
    pub single_use: bool,
    pub no_names_kept: bool,
    pub net: line::Net,
    /// The proxies for HTTP, HTTPS, and FTP, which win over the environment.
    pub proxies: [Option<OsString>; 3],
    pub no_proxy: Option<Vec<Vec<u8>>>,
    pub direct: bool,
    pub proxy_user: Option<OsString>,
    pub proxy_password: Option<OsString>,
    /// Tries for each file, where 0 means unlimited.
    pub tries: Option<u64>,
    /// The longest pause before another try, in seconds.
    pub retry_wait: Option<Duration>,
    pub retry_refused: bool,
    pub retry_host: bool,
    pub retry_codes: Vec<u16>,
    pub name_timeout: Option<Duration>,
    pub connect_timeout: Option<Duration>,
    pub read_timeout: Option<Duration>,
    pub wait: Option<Duration>,
    pub random_wait: bool,
    /// Bytes a second, or 0 for unlimited.
    pub rate: u64,
    pub load_cookies: Option<OsString>,
    pub save_cookies: Option<OsString>,
    pub keep_session: bool,
    pub no_cookies: bool,
    pub no_hsts: bool,
    pub hsts_file: Option<OsString>,
    pub hsts: hsts::Store,
    pub warc: warc::Settings,
    pub archive: Option<warc::Archive>,
    pub no_glob: bool,
    pub cover: ftp::Cover,
    pub active: bool,
    pub keep_listing: bool,
    /// --no-retr-symlinks.
    pub keep_symlinks: bool,
    pub keep_mode: bool,
    pub no_index: bool,
    /// The command line has one URL.
    pub single: bool,
    pub log_name: Option<(OsString, bool)>,
    pub log: log::Log,
    pub cookies: Cookies,
}

/// The cookies of the whole run.
pub(super) struct Cookies(RefCell<Jar>);
impl Default for Cookies {
    fn default() -> Self {
        Self(RefCell::new(Jar::new(Dialect::Wget)))
    }
}
impl Cookies {
    pub fn jar(&self) -> RefMut<'_, Jar> {
        self.0.borrow_mut()
    }
}

/// A verb with the body that goes along.
type Submission<'a> = (&'a [u8], Option<Vec<u8>>);

/// The messages that end the program before it does anything, whole, and its
/// status.
#[derive(Debug)]
pub(super) struct Stop(pub String, pub u8);
/// `line` is a whole line.
fn usage(line: String, code: u8) -> Stop {
    let more = tr!("Try `%s --help' for more options.\n", "wget");
    Stop(format!("{line}{}\n{more}", usage_line()), code)
}
/// What the C library says of an option.
fn misused(message: &str, parts: &[&[u8]]) -> Stop {
    let text = bu_messages::library(message, parts);
    usage(format!("wget: {}\n", String::from_utf8_lossy(&text)), 2)
}

/// A byte count with an optional fraction and a binary suffix.
pub(super) fn size(spec: &[u8]) -> Option<u64> {
    if spec == b"inf" {
        return Some(0);
    }
    let (number, unit) = match spec.split_last()? {
        (b'k' | b'K', number) => (number, 1u64 << 10),
        (b'm' | b'M', number) => (number, 1 << 20),
        (b'g' | b'G', number) => (number, 1 << 30),
        (b't' | b'T', number) => (number, 1 << 40),
        _ => (spec, 1),
    };
    let (whole, part) = split(number, b'.');
    if whole.len() + part.len() == 0 || !whole.iter().chain(part).all(u8::is_ascii_digit) {
        return None;
    }
    let whole = whole.iter().try_fold(0u64, |n, b| {
        n.checked_mul(10)?.checked_add(u64::from(b - b'0'))
    })?;
    let part = part
        .iter()
        .rev()
        .fold(0.0, |n, b| (n + f64::from(b - b'0')) / 10.0);
    whole
        .checked_mul(unit)?
        .checked_add((part * unit as f64) as u64)
}
/// Seconds, or minutes, hours, or days with a suffix. Zero is no limit.
fn period(spec: &[u8]) -> Option<Duration> {
    let (number, unit) = match spec.split_last()? {
        (b's', number) => (number, 1.0),
        (b'm', number) => (number, 60.0),
        (b'h', number) => (number, 3600.0),
        (b'd', number) => (number, 86400.0),
        _ => (spec, 1.0),
    };
    let plain = number.iter().all(|b| b.is_ascii_digit() || *b == b'.');
    let number: f64 = std::str::from_utf8(number).ok()?.parse().ok()?;
    Duration::try_from_secs_f64(number * unit)
        .ok()
        .filter(|_| plain)
}
fn number<T: std::str::FromStr>(spec: &[u8]) -> Option<T> {
    std::str::from_utf8(spec).ok()?.parse().ok()
}
/// Add the words of a list. An empty list drops the words before.
fn list(spec: &[u8], out: &mut Vec<Vec<u8>>) {
    if spec.is_empty() {
        out.clear();
    }
    let words = spec.split(|b| *b == b',').map(<[u8]>::trim_ascii);
    out.extend(words.filter(|w| !w.is_empty()).map(<[u8]>::to_vec));
}
/// The name of a setting without its case, dashes, and underscores.
fn plain(name: &[u8]) -> Vec<u8> {
    let kept = name.iter().filter(|b| !matches!(b, b'-' | b'_'));
    kept.map(u8::to_ascii_lowercase).collect()
}
/// The parts of a line such as `name = value`.
fn assignment(line: &[u8]) -> Option<(&[u8], &[u8])> {
    let line = line.trim_ascii();
    let named = |b: &&u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_');
    let end = line.iter().take_while(named).count();
    let rest = line[end..].trim_ascii_start().strip_prefix(b"=")?;
    (end > 0).then(|| (&line[..end], rest.trim_ascii()))
}

/// One reading of a long option: its place in the table, and whether the name
/// has a "no-" in front that turns it off.
fn long(name: &str, word: &str) -> std::result::Result<(usize, bool), Stop> {
    let mut fits = Vec::new();
    for (index, (long, _, kind, _)) in TABLE.iter().enumerate() {
        if *long == name {
            return Ok((index, false));
        }
        if long.starts_with(name) {
            fits.push((index, false, long.to_string()));
        }
        // The names under "no-" stand where netrc does.
        if matches!(kind, Flag | Maybe) || matches!(kind, Fixed("1")) {
            let off = format!("no-{long}");
            if off == name && *kind != Fixed("1") {
                return Ok((index, true));
            }
            if off.starts_with(name) {
                fits.push((index, true, off));
            }
        }
    }
    match &fits[..] {
        [] => Err(misused("%s: unrecognized option '%s%s'", &[b"--", word.as_bytes()])),
        [(index, off, _)] => Ok((*index, *off)),
        _ => {
            let (off, own): (Vec<_>, Vec<_>) = fits.iter().partition(|fit| fit.1);
            let names = off.iter().chain(&own).map(|fit| format!(" '--{}'", fit.2));
            let text = bu_messages::library("%s: option '%s%s' is ambiguous; possibilities:", &[b"--", name.as_bytes()]);
            let text = String::from_utf8_lossy(&text);
            Err(usage(format!("wget: {text}{}\n", names.collect::<String>()), 2))
        }
    }
}

impl Options {
    /// Set `name`, one of the names in the table without its dashes. The error
    /// is the whole message, which has `label` for the option or the setting.
    fn set(&mut self, label: &str, name: &str, value: OsString) -> std::result::Result<(), String> {
        let raw = value.as_bytes();
        let quoted = || bu_quote::locale(&value);
        let on = || match &raw.to_ascii_lowercase()[..] {
            b"on" | b"yes" | b"1" => Ok(true),
            b"off" | b"no" | b"0" => Ok(false),
            _ => Err(tr!("%s: %s: Invalid boolean %s; use `on' or `off'.\n", "wget", label, quoted())),
        };
        let time = || {
            if raw.starts_with(b"-") {
                return Err(tr!("%s: %s: Negative time period %s\n", "wget", label, quoted()));
            }
            period(raw).ok_or_else(|| tr!("%s: %s: Invalid time period %s\n", "wget", label, quoted()))
        };
        let bytes = || size(raw).ok_or_else(|| tr!("%s: %s: Invalid byte value %s\n", "wget", label, quoted()));
        // As with atoi(3), a word is zero.
        let count = || match raw {
            b"inf" => Ok(0),
            [b'-', ..] => Err(tr!("%s: %s: Invalid number %s.\n", "wget", label, quoted())),
            _ => {
                let digits = raw.iter().take_while(|b| b.is_ascii_digit()).count();
                Ok(number(&raw[..digits]).unwrap_or(0u64))
            }
        };
        let der = || match &raw.to_ascii_uppercase()[..] {
            b"PEM" => Ok(false),
            b"DER" | b"ASN1" => Ok(true),
            _ => Err(tr!("%s: %s: Invalid value %s.\n", "wget", label, quoted())),
        };
        let encoding = || match letters::named(raw) {
            None if !raw.is_empty() => Err(tr!("%s: %s: Invalid encoding %s.\n", "wget", label, quoted())),
            charset => Ok(charset),
        };
        let given = |value: OsString| Some(value);
        match name {
            "accept" => list(raw, &mut self.accept),
            "acceptregex" => self.accept_pattern = given(value),
            "addhostdir" => self.no_host = !on()?,
            "adjustextension" => self.adjust = on()?,
            "appendoutput" => self.log_name = Some((value, true)),
            "askpassword" => self.ask_password = on()?,
            "authnochallenge" => self.eager = on()?,
            "background" => self.background = on()?,
            "backupconverted" => self.backup = on()?,
            "backups" => self.backups = count()?.try_into().unwrap_or(u32::MAX),
            "base" => self.base = given(value),
            "bindaddress" => self.bind = given(value),
            "bodydata" => self.body_data = given(value),
            "bodyfile" => self.body_file = given(value),
            "cacertificate" => self.security.authority = given(value),
            "cadirectory" => self.security.directory = given(value),
            "cache" => self.fresh = !on()?,
            "certificate" => self.security.certificate.0 = given(value),
            "certificatetype" => self.security.certificate.1 = der()?,
            "checkcertificate" => {
                let quiet = raw.eq_ignore_ascii_case(b"quiet");
                let unusual =
                    || tr!("%s: %s: Invalid %s; use `on', `off' or `quiet'.\n", "wget", label, quoted());
                self.security.insecure = quiet || !on().map_err(|_| unusual())?;
                self.security.quiet = quiet;
            }
            "ciphers" => self.security.ciphers = given(value),
            "compression" => {
                self.decode = match raw {
                    b"auto" | b"gzip" => true,
                    b"none" => false,
                    _ => return Err(tr!("%s: %s: Invalid value %s.\n", "wget", label, quoted())),
                }
            }
            "connecttimeout" => self.connect_timeout = Some(time()?),
            "contentdisposition" => self.given_name = on()?,
            "contentonerror" => self.content_on_error = on()?,
            "continue" => self.resume = on()?,
            "convertfileonly" => self.convert_name = on()?,
            "convertlinks" => self.convert = on()?,
            "cookies" => self.no_cookies = !on()?,
            "crlfile" => self.security.revoked = given(value),
            "cutdirs" => self.cut = count()?.try_into().unwrap_or(usize::MAX),
            "defaultpage" => self.names.page = Some(raw.to_vec()),
            "deleteafter" => self.delete = on()?,
            "dirprefix" => self.prefix = given(value),
            "dirstruct" => self.directories = Some(on()?),
            "dnscache" => self.no_names_kept = !on()?,
            "dnstimeout" => self.name_timeout = Some(time()?),
            "domains" => list(raw, &mut self.domains),
            "dotstyle" => {
                let _ = self.progress.dotted(&value.to_string_lossy());
            }
            "excludedirectories" => list(raw, &mut self.exclude),
            "excludedomains" => list(raw, &mut self.other_domains),
            "followftp" => self.follow_ftp = on()?,
            "followtags" => list(raw, &mut self.follow_tags),
            "forcehtml" => self.html = on()?,
            "ftppassword" => self.ftp_password = given(value),
            "ftpproxy" => self.proxies[2] = given(value),
            "ftpuser" => self.ftp_user = given(value),
            "ftpscleardataconnection" => self.cover.clear_data = on()?,
            "ftpsfallbacktoftp" => self.cover.fallback = on()?,
            "ftpsimplicit" => self.cover.implicit = on()?,
            "ftpsresumessl" => self.cover.anew = !on()?,
            "glob" => self.no_glob = !on()?,
            "header" => {
                let (key, text) = split(raw, b':');
                let text = text.trim_ascii();
                if raw.is_empty() {
                    self.headers.clear();
                } else if !raw.contains(&b':')
                    || !bu_http::token(key)
                    || text.iter().any(|b| b.is_ascii_control() && *b != b'\t')
                {
                    return Err(tr!("%s: %s: Invalid header %s.\n", "wget", label, quoted()));
                } else {
                    self.headers.push((key.to_vec(), text.to_vec()));
                }
            }
            "hsts" => self.no_hsts = !on()?,
            "iri" => self.no_iri = !on()?,
            "localencoding" => self.names.letters = encoding()?,
            "remoteencoding" => self.remote_letters = encoding()?,
            "hstsfile" => self.hsts_file = given(value),
            "htmlify" => self.no_index = !on()?,
            "httpkeepalive" => self.single_use = !on()?,
            "httppassword" | "passwd" => self.http_password = given(value),
            "httpproxy" => self.proxies[0] = given(value),
            "httpsonly" => self.https_only = on()?,
            "httpsproxy" => self.proxies[1] = given(value),
            "httpuser" => self.http_user = given(value),
            "ifmodifiedsince" => self.no_since = !on()?,
            "ignorecase" => self.ignore_case = on()?,
            "ignorelength" => self.ignore_length = on()?,
            "ignoretags" => list(raw, &mut self.ignore_tags),
            "includedirectories" => list(raw, &mut self.include),
            "inet4only" => {
                self.families.0 = on()?;
                self.family = if on()? { Family::V4 } else { Family::Any }
            }
            "inet6only" => {
                self.families.1 = on()?;
                self.family = if on()? { Family::V6 } else { Family::Any }
            }
            "input" => self.input = given(value),
            "keepsessioncookies" => self.keep_session = on()?,
            "limitrate" => self.rate = bytes()?,
            "loadcookies" => self.load_cookies = given(value),
            "logfile" => self.log_name = Some((value, false)),
            "login" => self.ftp_user = given(value),
            "maxredirect" => self.redirects = Some(count()?.try_into().unwrap_or(usize::MAX)),
            "method" => {
                let verb = raw.to_ascii_uppercase();
                if !verb.is_empty() && !bu_http::token(&verb) {
                    return Err(tr!("%s: %s: Invalid value %s.\n", "wget", label, quoted()));
                }
                self.method = Some(verb).filter(|verb| !verb.is_empty())
            }
            // The manual: -m stands for -r -N -l inf --no-remove-listing, so a
            // later -l changes the depth.
            "mirror" => {
                if on()? {
                    (self.recursive, self.timestamp) = (true, true);
                    self.level = Some(0);
                    self.keep_listing = true;
                }
            }
            "netrc" => self.no_netrc = !on()?,
            "noclobber" => self.no_clobber = on()?,
            "noparent" => self.no_parent = on()?,
            "noproxy" => {
                let mut names = Vec::new();
                list(raw, &mut names);
                self.no_proxy = Some(names)
            }
            "outputdocument" => self.output = given(value),
            "pagerequisites" => self.requisites = on()?,
            "passiveftp" => self.active = !on()?,
            "password" => self.password = given(value),
            "pinnedpubkey" => self.security.pin = given(value),
            "postdata" => self.post_data = given(value),
            "postfile" => self.post_file = given(value),
            "preferfamily" => {
                let family = match &raw.to_ascii_lowercase()[..] {
                    b"ipv4" => Family::First4,
                    b"ipv6" => Family::First6,
                    b"none" => Family::Any,
                    _ => return Err(tr!("%s: %s: Invalid value %s.\n", "wget", label, quoted())),
                };
                // -4 and -6 are stronger, wherever they stand.
                if self.families == (false, false) {
                    self.family = family
                }
            }
            "preservepermissions" => self.keep_mode = on()?,
            "privatekey" => self.security.key.0 = given(value),
            "privatekeytype" => self.security.key.1 = der()?,
            "progress" => match self.progress.read(&value.to_string_lossy()) {
                Ok(()) => {}
                Err(Some(part)) => {
                    let part = bu_quote::locale(part);
                    bu_sys::eprintln!("{}", tr!("Invalid dot style specification %s; leaving unchanged.", part));
                },
                Err(None) => return Err(tr!("%s: %s: Invalid progress type %s.\n", "wget", label, quoted())),
            },
            "protocoldirectories" => self.scheme_directory = on()?,
            "proxypassword" => self.proxy_password = given(value),
            "proxyuser" => self.proxy_user = given(value),
            "quiet" => self.quiet = on()?,
            "quota" => self.quota = bytes()?,
            "randomwait" => self.random_wait = on()?,
            "readtimeout" => self.read_timeout = Some(time()?),
            "reclevel" => self.level = Some(count()?.try_into().unwrap_or(usize::MAX)),
            "recursive" => self.recursive = on()?,
            "referer" => self.referer = given(value),
            "regextype" => {
                self.perl = match raw {
                    b"posix" => false,
                    b"pcre" => true,
                    _ => return Err(tr!("%s: %s: Invalid value %s.\n", "wget", label, quoted())),
                }
            }
            "reject" => list(raw, &mut self.reject),
            "rejectedlog" => self.rejected_log = given(value),
            "rejectregex" => self.reject_pattern = given(value),
            "relativeonly" => self.relative = on()?,
            "removelisting" => self.keep_listing = !on()?,
            "reportspeed" => {
                if raw != b"bits" {
                    return Err(tr!("%s: %s: Invalid value %s.\n", "wget", label, quoted()));
                }
                self.progress.bits = true
            }
            "restrictfilenames" => self.names.read(raw).map_err(|()| {
                tr!(
                    "%s: %s: Invalid restriction %s,\n    use [unix|vms|windows],[lowercase|uppercase],[nocontrol],[ascii].\n",
                    "wget",
                    label,
                    quoted()
                )
            })?,
            "retrsymlinks" => self.keep_symlinks = !on()?,
            "retryconnrefused" => self.retry_refused = on()?,
            "retryonhosterror" => self.retry_host = on()?,
            "retryonhttperror" => {
                let codes = raw.split(|b| *b == b',').map(<[u8]>::trim_ascii);
                self.retry_codes = codes.filter_map(number).collect()
            }
            "robots" => self.no_robots = !on()?,
            "savecookies" => self.save_cookies = given(value),
            "saveheaders" => self.save_headers = on()?,
            "secureprotocol" => {
                self.security.protocol = Protocol::read(raw).ok_or_else(|| tr!("%s: %s: Invalid value %s.\n", "wget", label, quoted()))?
            }
            "serverresponse" => self.show = on()?,
            "showprogress" => self.progress.show = Some(on()?),
            "spanhosts" => self.span = on()?,
            "spider" => self.spider = on()?,
            "startpos" => self.start = Some(bytes()?),
            "strictcomments" => self.strict_comments = on()?,
            "timeout" => {
                let time = Some(time()?);
                self.name_timeout = time;
                self.connect_timeout = time;
                self.read_timeout = time
            }
            "timestamping" => self.timestamp = on()?,
            "tries" => self.tries = Some(count()?),
            "trustservernames" => self.last_name = on()?,
            "unlink" => self.unlink = on()?,
            "useproxy" => self.direct = !on()?,
            "useaskpass" => self.ask_program = given(value),
            "user" => self.user = given(value),
            "useragent" => self.agent = given(value),
            "useservertimestamps" => self.no_times = !on()?,
            "verbose" => {
                self.verbose = on()?;
                self.terse = !self.verbose;
            }
            "wait" => self.wait = Some(time()?),
            "waitretry" => self.retry_wait = Some(time()?),
            "warccdx" => self.warc.index = on()?,
            "warccdxdedup" => self.warc.known = given(value),
            "warccompression" => self.warc.plain = !on()?,
            "warcdigests" => self.warc.undigested = !on()?,
            "warcfile" => self.warc.file = given(value),
            "warcheader" => {
                if raw.is_empty() {
                    self.warc.headers.clear();
                } else if !raw.contains(&b':') || raw.iter().any(u8::is_ascii_control) {
                    return Err(tr!("%s: %s: Invalid WARC header %s.\n", "wget", label, quoted()));
                } else {
                    self.warc.headers.push(raw.to_vec());
                }
            }
            "warckeeplog" => self.warc.no_log = !on()?,
            "warcmaxsize" => self.warc.limit = bytes()?,
            "warctempdir" => self.warc.temporary = given(value),
            "xattr" => self.xattr = on()?,
            "debug" => self.debug = on()?,
            // These change nothing here: sources of random numbers, the encodings
            // of names, and what to keep of a Metalink download.
            _ => {}
        }
        Ok(())
    }
    /// Read a file of settings. The error is what to print about all of it, or
    /// None for a file that cannot be read.
    fn read_settings(&mut self, name: &OsStr) -> std::result::Result<(), Option<String>> {
        let text = std::fs::read(name).map_err(|_| None)?;
        let place = name.to_string_lossy();
        let mut wrong = String::new();
        for (index, line) in text.split(|b| *b == b'\n').enumerate() {
            let at = index + 1;
            let line = line.trim_ascii();
            if line.is_empty() || line.starts_with(b"#") {
                continue;
            }
            let Some((name, value)) = assignment(line) else {
                wrong += &tr!("%s: Syntax error in %s at line %d.\n", "wget", place, at);
                continue;
            };
            let shown = String::from_utf8_lossy(name);
            let Some(setting) = setting(name) else {
                let name = bu_quote::locale(&*shown);
                wrong += &tr!("%s: Unknown command %s in %s at line %d.\n", "wget", name, place, at);
                continue;
            };
            let value = OsStr::from_bytes(value).to_owned();
            if let Err(error) = self.set(&shown, setting, value) {
                wrong += &error;
                wrong += &tr!("%s: Error in %s at line %d.\n", "wget", place, at);
            }
        }
        if wrong.is_empty() {
            Ok(())
        } else {
            Err(Some(wrong))
        }
    }
    /// The files that hold for every run: that of the system, and that of the
    /// user or of --config.
    fn settings(&mut self, config: Option<&OsStr>) -> std::result::Result<(), Stop> {
        let system = OsStr::new("/etc/wgetrc");
        if let Err(Some(text)) = self.read_settings(system) {
            return Err(Stop(text, 2));
        }
        if let Some(name) = config {
            return self.read_settings(name).map_err(|text| {
                let name = name.to_string_lossy();
                let text = text.unwrap_or_default();
                Stop(text + &tr!("Exiting due to error in %s\n", name), 2)
            });
        }
        let name = match std::env::var_os("WGETRC").filter(|name| !name.is_empty()) {
            Some(name) => {
                if let Err(e) = std::fs::metadata(&name) {
                    return Err(Stop(
                        tr!("%s: WGETRC points to %s, which couldn't be accessed because of \
                             error: %s.\n", "wget", name.to_string_lossy(), bu_diag::file_error(&e)),
                        1,
                    ));
                }
                name
            }
            None => match home(".wgetrc") {
                Some(name) => name.into(),
                None => return Ok(()),
            },
        };
        match self.read_settings(&name) {
            Err(Some(text)) => Err(Stop(text, 2)),
            _ => Ok(()),
        }
    }

    /// The name and the password for a server, unless there is none to send.
    /// Those of the options are for a server that the user named, which `own`
    /// tells.
    pub fn login(&self, url: &Url, own: bool) -> Result<Option<auth::Login>> {
        let (user, password) = if url.scheme.is_ftp() {
            (&self.ftp_user, &self.ftp_password)
        } else {
            (&self.http_user, &self.http_password)
        };
        let user = user.as_ref().or(self.user.as_ref()).filter(|_| own);
        let password = password.as_ref().or(self.password.as_ref());
        let password = password.filter(|_| own);
        let given = url.login.as_deref().map(|login| split(login, b':').0);
        let name = given.filter(|name| !name.is_empty()).map(url::decode);
        let name = name.or_else(|| user.map(|user| user.as_bytes().to_vec()));
        let secret = url
            .login
            .as_ref()
            .is_some_and(|login| login.contains(&b':'));
        if name.is_none() || !secret && password.is_none() {
            if let Some(login) = self.kept(url, name.as_deref())? {
                return Ok(Some(login));
            }
        }
        auth::Login::new(url.login.as_deref(), user, password)
    }
    /// Options that GNU refuses together, with its messages.
    pub fn conflict(&self) -> Option<String> {
        let post = self.post_data.is_some() || self.post_file.is_some();
        let body = self.body_data.is_some() || self.body_file.is_some();
        let single = self.single && self.input.is_none() && !self.walks();
        let usage = |text: &str| text.to_owned() + &usage_line();
        [
            (
                self.quiet && self.verbose,
                usage(&tr!("Can't be verbose and quiet at the same time.\n")),
            ),
            (
                (self.convert || self.convert_name) && self.output.is_some() && !single,
                usage(&tr!(
                    "Cannot specify both -k or --convert-file-only and -O if multiple URLs \
                     are given, or in combination\nwith -p or -r. See the manual for \
                     details.\n\n"
                )),
            ),
            (
                self.post_data.is_some() && self.post_file.is_some(),
                tr!("You cannot specify both --post-data and --post-file.\n").into(),
            ),
            (
                post && self.method.is_some(),
                tr!("You cannot use --post-data or --post-file along with --method. \
                 --method expects data through --body-data and --body-file options\n").into(),
            ),
            (
                body && self.method.is_none(),
                tr!("You must specify a method through --method=HTTPMethod to use with \
                 --body-data or --body-file.\n").into(),
            ),
            (
                self.body_data.is_some() && self.body_file.is_some(),
                tr!("You cannot specify both --body-data and --body-file.\n").into(),
            ),
        ]
        .into_iter()
        .find_map(|(wrong, message)| wrong.then_some(message))
    }
    /// The verb and the body to send, if not a plain GET. A body file is read
    /// for each URL.
    pub fn body(&self) -> Result<Option<Submission<'_>>> {
        let data = self.body_data.as_ref().or(self.post_data.as_ref());
        let name = self.body_file.as_ref().or(self.post_file.as_ref());
        let body = match (data, name) {
            (Some(data), _) => Some(data.as_bytes().to_vec()),
            (None, Some(name)) => match std::fs::read(name) {
                Ok(body) => Some(body),
                Err(e) => {
                    let name = bu_quote::locale(name);
                    let reason = bu_diag::file_error(&e);
                    self.note(tr!("BODY data file %s missing: %s\n", name, reason));
                    return Err(told(3));
                }
            },
            (None, None) => None,
        };
        Ok(match &self.method {
            Some(verb) => Some((verb, body)),
            None => body.map(|body| (&b"POST"[..], Some(body))),
        })
    }

    /// Whether pages are read for links at all.
    pub fn walks(&self) -> bool {
        self.recursive || self.requisites
    }
    /// Whether the run only asks about files. --method=HEAD does the same.
    pub fn checks(&self) -> bool {
        self.spider || self.method.as_deref() == Some(b"HEAD")
    }
    pub fn converts(&self) -> bool {
        self.convert || self.convert_name
    }
    /// Whether files go into directories named after the URL.
    pub fn tree(&self) -> bool {
        let alone = self.checks() && !self.recursive;
        self.directories.unwrap_or(self.walks() && !alone)
    }
    /// How often to try one file.
    pub fn attempts(&self) -> u64 {
        match self.tries {
            Some(0) => u64::MAX,
            Some(tries) => tries,
            None => 20,
        }
    }

    pub fn parse(
        args: impl Iterator<Item = OsString>,
    ) -> std::result::Result<(Self, Vec<OsString>), Stop> {
        let mut args: std::collections::VecDeque<OsString> = args.collect();
        let mut opt = Self::default();
        let mut urls = Vec::new();
        let mut words = Vec::new();
        // POSIX has no options after the first operand.
        let strict = std::env::var_os("POSIXLY_CORRECT").is_some();
        while let Some(arg) = args.pop_front() {
            let raw = arg.as_bytes();
            if raw == b"--" {
                urls.extend(args);
                break;
            } else if let Some(word) = raw.strip_prefix(b"--") {
                let (name, value) = split(word, b'=');
                let whole = String::from_utf8_lossy(word);
                let (index, off) = long(&String::from_utf8_lossy(name), &whole)?;
                let (name, _, kind, setting) = TABLE[index];
                let mut attached = word
                    .contains(&b'=')
                    .then(|| OsStr::from_bytes(value).to_owned());
                let mut kind = kind;
                if let (Fixed(way), "noclobber" | "noparent", true) =
                    (kind, setting, attached.is_some())
                {
                    // `--parent=off` is another way to write --no-parent.
                    kind = Flag;
                    if way == "0" {
                        attached = match &value.to_ascii_lowercase()[..] {
                            b"on" | b"yes" | b"1" => Some("0".into()),
                            b"off" | b"no" | b"0" => Some("1".into()),
                            _ => attached,
                        };
                    }
                }
                if attached.is_some() && (off || matches!(kind, Fixed(_))) {
                    let no = if off { "no-" } else { "" };
                    return Err(misused(
                        "%s: option '%s%s' doesn't allow an argument",
                        &[b"--", format!("{no}{name}").as_bytes()],
                    ));
                }
                let value = match (kind, attached) {
                    _ if off => "0".into(),
                    (Fixed(value), _) => value.into(),
                    (_, Some(value)) => value,
                    (Flag, None) => "1".into(),
                    (Maybe, None) => "1".into(),
                    (Value, None) => args.pop_front().ok_or_else(|| {
                        misused("%s: option '%s%s' requires an argument", &[b"--", name.as_bytes()])
                    })?,
                };
                // --no-verbose turns --verbose off, and --no-parent is one of its own.
                let name = match kind {
                    Fixed("0") => name.strip_prefix("no-").unwrap_or(name),
                    _ => name,
                };
                words.push((name.to_string(), setting, value));
            } else if raw.len() > 1 && raw.starts_with(b"-") {
                let mut letters = &raw[1..];
                while let Some((&letter, rest)) = letters.split_first() {
                    letters = rest;
                    let shown = char::from(letter);
                    if letter == b'n' {
                        // What follows are the letters of -nc, -nv, and so on.
                        if letters.is_empty() {
                            return Err(misused("%s: option requires an argument -- '%c'", &[b"n"]));
                        }
                        for letter in std::mem::take(&mut letters) {
                            let own = [b'n', *letter];
                            let entry = TABLE.iter().find(|entry| entry.1.as_bytes() == own);
                            let Some((_, _, Fixed(value), setting)) = entry else {
                                let shown = char::from(*letter);
                                return Err(usage(tr!("%s: illegal option -- `-n%c'\n", "wget", shown), 1));
                            };
                            words.push(("no".into(), *setting, value.into()));
                        }
                        break;
                    }
                    let entry = TABLE.iter().find(|entry| entry.1.as_bytes() == [letter]);
                    let Some((name, _, kind, setting)) = entry else {
                        return Err(misused("%s: invalid option -- '%c'", &[shown.to_string().as_bytes()]));
                    };
                    let value = match kind {
                        Fixed(value) => value.into(),
                        Flag | Maybe => "1".into(),
                        Value if letters.is_empty() => args.pop_front().ok_or_else(|| {
                            misused("%s: option requires an argument -- '%c'", &[shown.to_string().as_bytes()])
                        })?,
                        Value => OsStr::from_bytes(std::mem::take(&mut letters)).to_owned(),
                    };
                    words.push((name.to_string(), *setting, value));
                }
            } else {
                urls.push(arg);
                if strict {
                    urls.extend(args);
                    break;
                }
            }
        }
        for (_, setting, _) in &words {
            let text = match *setting {
                "help" => bu_messages::help(HELP).into_owned(),
                "version" => bu_diag::version_line("wget", env!("CARGO_PKG_VERSION")) + "\n",
                _ => continue,
            };
            return Err(Stop(text, 0));
        }
        if !words.iter().any(|(_, setting, _)| *setting == "noconfig") {
            let config = words.iter().rfind(|(_, setting, _)| *setting == "config");
            opt.settings(config.map(|(_, _, value)| value.as_os_str()))?;
        }
        for (name, setting, value) in words {
            if setting == "execute" {
                opt.execute(&value)?;
                continue;
            }
            let label = format!("--{name}");
            opt.told(&label, setting, &value);
            opt.set(&label, setting, value).map_err(|error| Stop(error, 2))?;
        }
        if opt.ask_program.as_ref().is_some_and(|name| name.is_empty()) {
            opt.ask_program = ["WGET_ASKPASS", "SSH_ASKPASS"]
                .iter()
                .find_map(|name| std::env::var_os(name).filter(|value| !value.is_empty()));
            if opt.ask_program.is_none() {
                let text = tr!("use-askpass requires a string or either environment variable \
                            WGET_ASKPASS or SSH_ASKPASS to be set.\n");
                return Err(Stop(text.into(), 2));
            }
        }
        opt.clash()?;
        if urls.is_empty() && opt.input.is_none() {
            return Err(usage(tr!("%s: missing URL\n", "wget"), 1));
        }
        opt.single = urls.len() == 1;
        opt.prepare()?;
        Ok((opt, urls))
    }
    /// Options that do not go together, in the order in which the original
    /// looks at them, before it asks for a URL.
    fn clash(&mut self) -> std::result::Result<(), Stop> {
        let stop = |text: &str| Err(Stop(text.to_owned() + &usage_line(), 1));
        let converts = [
            (self.convert, "--convert-links"),
            (self.convert_name, "--convert-file-only"),
        ];
        let converts = converts.iter().find(|(given, _)| *given);
        if let Some((_, way)) = converts.filter(|_| self.no_clobber) {
            bu_sys::eprintln!("{}", match *way {
                "--convert-links" => {
                    tr!("Both --no-clobber and --convert-links were specified, only --convert-links will be used.")
                }
                _ => tr!(
                    "Both --no-clobber and --convert-file-only were specified, only --convert-file-only will be used."
                ),
            });
            self.no_clobber = false;
        }
        if self.no_clobber && self.timestamp {
            return stop(&tr!("Can't timestamp and not clobber old files at the same time.\n"));
        }
        if self.families == (true, true) {
            return stop(&tr!("Cannot specify both --inet4-only and --inet6-only.\n"));
        }
        if self.warc.file.is_some() {
            // These would leave a reply out of the archive, or a part of it.
            if std::mem::take(&mut self.no_clobber) {
                bu_sys::eprintln!("{}", tr!("WARC output does not work with --no-clobber, --no-clobber will be disabled."));
            }
            if std::mem::take(&mut self.timestamp) {
                bu_sys::eprintln!("{}", tr!("WARC output does not work with timestamping, timestamping will be disabled."));
            }
            if self.spider {
                return Err(Stop(tr!("WARC output does not work with --spider.\n").into(), 1));
            }
            if std::mem::take(&mut self.resume) | self.start.take().is_some() {
                bu_sys::eprintln!("{}", tr!("WARC output does not work with --continue or --start-pos, they will be disabled."));
            }
        }
        if self.ask_password {
            if self.password.is_some() {
                return stop(&tr!("Cannot specify both --ask-password and --password.\n"));
            }
            if [&self.user, &self.http_user, &self.ftp_user]
                .iter()
                .all(|user| user.is_none())
            {
                bu_sys::eprintln!("{}", tr!("WARNING: No username set with --ask-password. \
                     This is usually not what you want."));
            }
        }
        Ok(())
    }
    /// -e takes a line of the settings file.
    fn execute(&mut self, line: &OsStr) -> std::result::Result<(), Stop> {
        let parts = assignment(line.as_bytes());
        let found = parts.and_then(|(name, value)| Some((name, setting(name)?, value)));
        let Some((name, setting, value)) = found else {
            let line = bu_quote::locale(line);
            return Err(Stop(tr!("%s: Invalid --execute command %s\n", "wget", line), 2));
        };
        let (name, value) = (String::from_utf8_lossy(name), OsStr::from_bytes(value));
        self.told(&name, setting, value);
        self.set(&name, setting, value.to_owned()).map_err(|error| Stop(error, 2))
    }
    /// After -d the options say what they set, and never a password.
    fn told(&self, name: &str, setting: &str, value: &OsStr) {
        if self.debug {
            let value = match value.as_bytes() {
                _ if setting.ends_with("password") && setting != "askpassword" => {
                    "*password*".into()
                }
                value if value.windows(3).any(|w| w == b"://") => masked(value),
                value => String::from_utf8_lossy(value).into_owned(),
            };
            let value = log::harmless(&value);
            bu_sys::eprintln!("Setting {name} ({setting}) to {value}");
        }
    }
    /// Drop what does not go with -O, and say so in the log.
    pub fn settle(&mut self) {
        if self.output.is_none() {
            return;
        }
        if self.walks() {
            self.note(tr!("WARNING: combining -O with -r or -p will mean that all downloaded content\n\
                 will be placed in the single file you specified.\n\n"));
        }
        if self.timestamp {
            self.note(tr!("WARNING: timestamping does nothing in combination with -O. See the manual\n\
                 for details.\n\n"));
            self.timestamp = false;
        }
    }
    /// Settle what one option means for another.
    fn prepare(&mut self) -> std::result::Result<(), Stop> {
        for (given, regex) in [
            (&self.accept_pattern, &mut self.accept_regex),
            (&self.reject_pattern, &mut self.reject_regex),
        ] {
            if let Some(text) = given {
                let pattern = spider::Pattern::new(text.as_bytes(), self.perl);
                *regex = Some(pattern.map_err(|error| {
                    let text = bu_quote::locale(text);
                    Stop(tr!("Invalid regular expression %s, %s\n", text, error), 1)
                })?);
            }
        }
        if self.start.is_some() && self.resume {
            self.note(tr!("Specifying both --start-pos and --continue is not recommended; --continue \
                 will be disabled.\n"));
            self.resume = false;
        }
        if self.no_iri {
            self.names.letters = None;
        }
        Ok(())
    }
}
/// The setting that a name in a file or after -e stands for.
fn setting(name: &[u8]) -> Option<&'static str> {
    let name = plain(name);
    let names = TABLE
        .iter()
        .map(|entry| entry.3)
        .chain(MORE_SETTINGS.iter().copied());
    // Some options have a name for a file that differs from the setting.
    let own = TABLE.iter().map(|entry| (entry.0, entry.3));
    let known = |name: &&str| {
        !matches!(
            *name,
            "help" | "version" | "execute" | "config" | "noconfig"
        )
    };
    names
        .filter(known)
        .find(|setting| setting.as_bytes() == name)
        .or_else(|| {
            let same = |entry: &(&str, &str)| plain(entry.0.as_bytes()) == name;
            own.filter(|entry| known(&entry.1))
                .find(same)
                .map(|entry| entry.1)
        })
}
/// A file in the home directory.
pub(super) fn home(name: &str) -> Option<std::path::PathBuf> {
    let home = std::env::var_os("HOME").filter(|home| !home.is_empty())?;
    Some(Path::new(&home).join(name))
}
