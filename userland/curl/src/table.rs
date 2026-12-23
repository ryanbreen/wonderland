//! Every option of curl(1): its names, and what its value can be.

/// What an option takes.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Takes {
    /// Nothing. --no-NAME turns it off.
    Switch,
    /// Nothing, and there is no way back.
    Fixed,
    /// Any text.
    Text,
    /// Text that is not empty.
    Word,
    /// A file name. One that looks like an option gets a warning.
    File,
    /// A whole number from 0.
    Count,
    /// Seconds, which can have a fraction.
    Seconds,
    /// A number with an optional unit: b, k, m, g, t, or p.
    Size,
}
use Takes::*;

pub(crate) struct Rule {
    pub(crate) name: &'static str,
    /// Its letter, or 0.
    pub(crate) short: u8,
    pub(crate) takes: Takes,
    /// Whether the option counts for every transfer, also across --next.
    pub(crate) global: bool,
}
const fn rule(name: &'static str, short: u8, takes: Takes) -> Rule {
    Rule {
        name,
        short,
        takes,
        global: false,
    }
}
const fn global(name: &'static str, short: u8, takes: Takes) -> Rule {
    Rule {
        name,
        short,
        takes,
        global: true,
    }
}

/// Other names of the same options.
const ALIASES: [(&str, &str); 5] = [
    // These two say no, so they stand for the opposite.
    ("disable-eprt", "eprt"),
    ("disable-epsv", "epsv"),
    ("show-headers", "include"),
    ("ftp-ssl", "ssl"),
    ("ftp-ssl-reqd", "ssl-reqd"),
];

/// Options that do nothing anymore but say so.
pub(crate) const GONE: [&str; 8] = [
    "egd-file",
    "krb",
    "metalink",
    "npn",
    "ntlm-wb",
    "random-file",
    "sslv2",
    "sslv3",
];

/// Options for parts of libcurl that this build does not have. The reference
/// built without them says the same.
pub(crate) const LACKING: [&str; 28] = [
    "alt-svc",
    "aws-sigv4",
    "crlfile",
    "dns-interface",
    "dns-ipv4-addr",
    "dns-ipv6-addr",
    "dns-servers",
    "doh-url",
    "ech",
    "http3",
    "http3-only",
    "interface",
    "ip-tos",
    "libcurl",
    "negotiate",
    "ntlm",
    "proxy-crlfile",
    "proxy-http2",
    "proxy-negotiate",
    "proxy-ntlm",
    "proxy-tlsauthtype",
    "proxy-tlspassword",
    "proxy-tlsuser",
    "ssl-sessions",
    "tlsauthtype",
    "tlspassword",
    "tlsuser",
    "vlan-priority",
];

/// The rule for a long name.
pub(crate) fn long(name: &str) -> Option<&'static Rule> {
    let alias = ALIASES.iter().find(|(other, _)| *other == name);
    let name = alias.map_or(name, |(_, name)| name);
    TABLE.iter().find(|rule| rule.name == name)
}
pub(crate) fn short(letter: u8) -> Option<&'static Rule> {
    TABLE
        .iter()
        .find(|rule| rule.short == letter && letter != 0)
}

/// Switches whose names say no to something stand here by what they turn off,
/// so -N is --no-buffer.
pub(crate) fn negative(letter: u8) -> bool {
    letter == b'N'
}

const TABLE: &[Rule] = &[
    rule("abstract-unix-socket", 0, File),
    rule("alpn", 0, Switch),
    rule("alt-svc", 0, Text),
    rule("anyauth", 0, Fixed),
    rule("append", b'a', Switch),
    rule("aws-sigv4", 0, Text),
    rule("basic", 0, Switch),
    rule("buffer", b'N', Switch),
    rule("ca-native", 0, Switch),
    rule("cacert", 0, File),
    rule("capath", 0, File),
    rule("cert", b'E', File),
    rule("cert-status", 0, Switch),
    rule("cert-type", 0, Word),
    rule("ciphers", 0, Word),
    rule("clobber", 0, Switch),
    rule("compressed", 0, Switch),
    rule("compressed-ssh", 0, Switch),
    rule("config", b'K', File),
    rule("connect-timeout", 0, Seconds),
    rule("connect-to", 0, Text),
    rule("continue-at", b'C', Text),
    rule("cookie", b'b', Text),
    rule("cookie-jar", b'c', Word),
    rule("create-dirs", 0, Switch),
    rule("create-file-mode", 0, Text),
    rule("crlf", 0, Switch),
    rule("crlfile", 0, File),
    rule("curves", 0, Word),
    rule("data", b'd', Text),
    rule("data-ascii", 0, Text),
    rule("data-binary", 0, Text),
    rule("data-raw", 0, Text),
    rule("data-urlencode", 0, Text),
    rule("delegation", 0, Text),
    rule("digest", 0, Switch),
    rule("disable", b'q', Switch),
    rule("disallow-username-in-url", 0, Switch),
    rule("dns-interface", 0, Text),
    rule("dns-ipv4-addr", 0, Text),
    rule("dns-ipv6-addr", 0, Text),
    rule("dns-servers", 0, Text),
    rule("doh-cert-status", 0, Switch),
    rule("doh-insecure", 0, Switch),
    rule("doh-url", 0, Text),
    rule("dump-ca-embed", 0, Fixed),
    rule("dump-header", b'D', File),
    rule("ech", 0, Text),
    rule("egd-file", 0, Text),
    rule("engine", 0, Word),
    rule("eprt", 0, Switch),
    rule("epsv", 0, Switch),
    rule("etag-compare", 0, File),
    rule("etag-save", 0, File),
    rule("expect100-timeout", 0, Seconds),
    rule("fail", b'f', Switch),
    global("fail-early", 0, Switch),
    rule("fail-with-body", 0, Switch),
    rule("false-start", 0, Switch),
    rule("form", b'F', Text),
    rule("form-escape", 0, Switch),
    rule("form-string", 0, Text),
    rule("ftp-account", 0, Word),
    rule("ftp-alternative-to-user", 0, Word),
    rule("ftp-create-dirs", 0, Switch),
    rule("ftp-method", 0, Text),
    rule("ftp-pasv", 0, Fixed),
    rule("ftp-port", b'P', Word),
    rule("ftp-pret", 0, Switch),
    rule("ftp-skip-pasv-ip", 0, Switch),
    rule("ftp-ssl-ccc", 0, Switch),
    rule("ftp-ssl-ccc-mode", 0, Text),
    rule("ftp-ssl-control", 0, Switch),
    rule("get", b'G', Switch),
    rule("globoff", b'g', Switch),
    rule("happy-eyeballs-timeout-ms", 0, Count),
    rule("haproxy-clientip", 0, Word),
    rule("haproxy-protocol", 0, Switch),
    rule("head", b'I', Switch),
    rule("header", b'H', Text),
    rule("help", b'h', Fixed),
    rule("hostpubmd5", 0, Word),
    rule("hostpubsha256", 0, Word),
    rule("hsts", 0, Text),
    rule("http0.9", 0, Switch),
    rule("http1.0", b'0', Fixed),
    rule("http1.1", 0, Fixed),
    rule("http2", 0, Fixed),
    rule("http2-prior-knowledge", 0, Fixed),
    rule("http3", 0, Fixed),
    rule("http3-only", 0, Fixed),
    rule("ignore-content-length", 0, Switch),
    rule("include", b'i', Switch),
    rule("insecure", b'k', Switch),
    rule("interface", 0, Word),
    rule("ip-tos", 0, Text),
    rule("ipfs-gateway", 0, Word),
    rule("ipv4", b'4', Fixed),
    rule("ipv6", b'6', Fixed),
    rule("json", 0, Text),
    rule("junk-session-cookies", b'j', Switch),
    rule("keepalive", 0, Switch),
    rule("keepalive-cnt", 0, Count),
    rule("keepalive-time", 0, Count),
    rule("key", 0, File),
    rule("key-type", 0, Word),
    rule("krb", 0, Word),
    global("libcurl", 0, Word),
    rule("limit-rate", 0, Size),
    rule("list-only", b'l', Switch),
    rule("local-port", 0, Text),
    rule("location", b'L', Switch),
    rule("location-trusted", 0, Switch),
    rule("login-options", 0, Text),
    rule("mail-auth", 0, Word),
    rule("mail-from", 0, Word),
    rule("mail-rcpt", 0, Text),
    rule("mail-rcpt-allowfails", 0, Switch),
    rule("manual", b'M', Fixed),
    rule("max-filesize", 0, Size),
    rule("max-redirs", 0, Text),
    rule("max-time", b'm', Seconds),
    rule("metalink", 0, Switch),
    rule("mptcp", 0, Switch),
    rule("negotiate", 0, Switch),
    rule("netrc", b'n', Switch),
    rule("netrc-file", 0, File),
    rule("netrc-optional", 0, Switch),
    rule("next", b':', Fixed),
    rule("noproxy", 0, Text),
    rule("npn", 0, Switch),
    rule("ntlm", 0, Switch),
    rule("ntlm-wb", 0, Switch),
    rule("oauth2-bearer", 0, Word),
    rule("output", b'o', File),
    rule("output-dir", 0, Word),
    global("parallel", b'Z', Switch),
    global("parallel-immediate", 0, Switch),
    global("parallel-max", 0, Count),
    rule("pass", 0, Word),
    rule("path-as-is", 0, Switch),
    rule("pinnedpubkey", 0, Word),
    rule("post301", 0, Switch),
    rule("post302", 0, Switch),
    rule("post303", 0, Switch),
    rule("preproxy", 0, Word),
    global("progress-bar", b'#', Switch),
    global("progress-meter", 0, Switch),
    rule("proto", 0, Text),
    rule("proto-default", 0, Word),
    rule("proto-redir", 0, Text),
    rule("proxy", b'x', Text),
    rule("proxy-anyauth", 0, Switch),
    rule("proxy-basic", 0, Switch),
    rule("proxy-ca-native", 0, Switch),
    rule("proxy-cacert", 0, File),
    rule("proxy-capath", 0, File),
    rule("proxy-cert", 0, File),
    rule("proxy-cert-type", 0, Word),
    rule("proxy-ciphers", 0, Word),
    rule("proxy-crlfile", 0, File),
    rule("proxy-digest", 0, Switch),
    rule("proxy-header", 0, Text),
    rule("proxy-http2", 0, Switch),
    rule("proxy-insecure", 0, Switch),
    rule("proxy-key", 0, File),
    rule("proxy-key-type", 0, Word),
    rule("proxy-negotiate", 0, Switch),
    rule("proxy-ntlm", 0, Switch),
    rule("proxy-pass", 0, Text),
    rule("proxy-pinnedpubkey", 0, Word),
    rule("proxy-service-name", 0, Word),
    rule("proxy-ssl-allow-beast", 0, Switch),
    rule("proxy-ssl-auto-client-cert", 0, Switch),
    rule("proxy-tls13-ciphers", 0, Word),
    rule("proxy-tlsauthtype", 0, Text),
    rule("proxy-tlspassword", 0, Text),
    rule("proxy-tlsuser", 0, Text),
    rule("proxy-tlsv1", 0, Fixed),
    rule("proxy-user", b'U', Text),
    rule("proxy1.0", 0, Word),
    rule("proxytunnel", b'p', Switch),
    rule("pubkey", 0, Word),
    rule("quote", b'Q', Text),
    rule("random-file", 0, Text),
    rule("range", b'r', Word),
    global("rate", 0, Text),
    rule("raw", 0, Switch),
    rule("referer", b'e', Text),
    rule("remote-header-name", b'J', Switch),
    rule("remote-name", b'O', Switch),
    rule("remote-name-all", 0, Switch),
    rule("remote-time", b'R', Switch),
    rule("remove-on-error", 0, Switch),
    rule("request", b'X', Word),
    rule("request-target", 0, Word),
    rule("resolve", 0, Text),
    rule("retry", 0, Count),
    rule("retry-all-errors", 0, Switch),
    rule("retry-connrefused", 0, Switch),
    rule("retry-delay", 0, Count),
    rule("retry-max-time", 0, Count),
    rule("sasl-authzid", 0, Word),
    rule("sasl-ir", 0, Switch),
    rule("service-name", 0, Word),
    rule("sessionid", 0, Switch),
    global("show-error", b'S', Switch),
    rule("sigalgs", 0, Word),
    global("silent", b's', Switch),
    rule("skip-existing", 0, Switch),
    rule("socks4", 0, Word),
    rule("socks4a", 0, Word),
    rule("socks5", 0, Word),
    rule("socks5-basic", 0, Switch),
    rule("socks5-gssapi", 0, Switch),
    rule("socks5-gssapi-nec", 0, Switch),
    rule("socks5-gssapi-service", 0, Text),
    rule("socks5-hostname", 0, Word),
    rule("speed-limit", b'Y', Count),
    rule("speed-time", b'y', Count),
    rule("ssl", 0, Switch),
    rule("ssl-allow-beast", 0, Switch),
    rule("ssl-auto-client-cert", 0, Switch),
    rule("ssl-no-revoke", 0, Switch),
    rule("ssl-reqd", 0, Switch),
    rule("ssl-revoke-best-effort", 0, Switch),
    rule("ssl-sessions", 0, File),
    rule("sslv2", b'2', Fixed),
    rule("sslv3", b'3', Fixed),
    global("stderr", 0, File),
    global("styled-output", 0, Switch),
    rule("suppress-connect-headers", 0, Switch),
    rule("tcp-fastopen", 0, Switch),
    rule("tcp-nodelay", 0, Switch),
    rule("telnet-option", b't', Text),
    rule("tftp-blksize", 0, Count),
    rule("tftp-no-options", 0, Switch),
    rule("time-cond", b'z', Text),
    rule("tls-earlydata", 0, Switch),
    rule("tls-max", 0, Text),
    rule("tls13-ciphers", 0, Word),
    rule("tlsauthtype", 0, Text),
    rule("tlspassword", 0, Text),
    rule("tlsuser", 0, Text),
    rule("tlsv1", b'1', Fixed),
    rule("tlsv1.0", 0, Fixed),
    rule("tlsv1.1", 0, Fixed),
    rule("tlsv1.2", 0, Fixed),
    rule("tlsv1.3", 0, Fixed),
    rule("tr-encoding", 0, Switch),
    global("trace", 0, File),
    global("trace-ascii", 0, File),
    global("trace-config", 0, Text),
    global("trace-ids", 0, Switch),
    global("trace-time", 0, Switch),
    rule("unix-socket", 0, File),
    rule("upload-file", b'T', File),
    rule("url", 0, Text),
    rule("url-query", 0, Text),
    rule("use-ascii", b'B', Switch),
    rule("user", b'u', Text),
    rule("user-agent", b'A', Text),
    rule("variable", 0, Text),
    global("verbose", b'v', Switch),
    rule("version", b'V', Fixed),
    rule("vlan-priority", 0, Count),
    rule("write-out", b'w', Text),
    rule("xattr", 0, Switch),
];

#[test]
fn the_manual_explains_every_option() {
    let explained = |name: String| super::help::explains(&name);
    for rule in TABLE {
        let long = ["", "no-", "disable-"]
            .iter()
            .any(|no| explained(format!("--{no}{}", rule.name)));
        assert!(long, "--{}", rule.name);
        assert!(
            rule.short == 0 || explained(format!("-{}", rule.short as char)),
            "-{}",
            rule.short as char
        );
    }
}
#[test]
fn names_and_letters_are_unique() {
    for (at, one) in TABLE.iter().enumerate() {
        for two in &TABLE[at + 1..] {
            assert_ne!(one.name, two.name);
            assert!(one.short != two.short || one.short == 0, "{}", one.name);
        }
    }
    for name in GONE.iter().chain(&LACKING) {
        assert!(long(name).is_some(), "{name}");
    }
}
