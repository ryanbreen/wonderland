//! The texts that end the command: --help, --version, --manual, and lists.
use super::{console, options::Text};
use std::io::{self, Write};

const HELP: &str = "Usage: curl [OPTIONS] URL ...
Transfer over HTTP, HTTPS, FTP, or TFTP, or from a file. Write what arrives to
standard output by default. {a,b} and [1-9] in a URL stand for several URLs.
 -h -X, -M       explain one option such as -X, or show the whole manual
 -K FILE, -q     read options from FILE, or skip .curlrc (-q comes first)
 -:, --next      give the URLs that follow options of their own
 -Z              do the transfers at the same time (--parallel-max N)
Output
 -o FILE, -O     save as FILE (#1 is what a pattern stands for) or the last
                 path component
 --remote-name-all, -J
                 do so for every URL, or use the name the server gives
 --output-dir D  save files in D (--create-dirs makes directories)
 --no-clobber, --skip-existing, --remove-on-error
                 keep an old file, skip its URL, or drop a partial file
 -R, -z TIME     keep the server's file time, or fetch only what is newer
 --etag-save FILE, --etag-compare FILE
                 save the entity tag, or fetch only what has another one
 -C -            resume from the local file size (or from an offset)
 -s, -S          silence messages and the progress meter, or keep errors
 -#, --no-progress-meter
                 show a bar for the progress, or nothing
 -v, --trace FILE, --trace-ascii FILE
                 show what goes on, with every byte in FILE
 -w FORMAT       print transfer information such as %{http_code}
 --libcurl FILE  write a C program that does the same as this command
Requests
 -L, -f          follow redirects or fail on HTTP errors
 -I, -i, -D FILE request headers only, include headers, or save them
 -X VERB, -H H   select a method or supply a request header
 -d DATA, -G     submit data (use @FILE to read it) or put it in the query
 --url-query Q   add to the query
 -F NAME=VALUE   submit a multipart form (use @FILE to attach a file)
 --json DATA     submit JSON
 --variable NAME=VALUE, --expand-OPTION
                 set a variable, or use {{NAME}} in the value of OPTION
 -b DATA, -c F   send cookies (or those in a file), or save them to F
 --compressed    accept a compressed body and decompress it
 -T FILE         send FILE (- for stdin): HTTP PUT, FTP STOR, or a TFTP
                 write; a URL ending in / gets the file's name
 -l, -Q COMMAND  list only the names in an FTP directory, or send a command
 -r A-B          fetch only bytes A to B
 --mail-from ADDRESS, --mail-rcpt ADDRESS
                 send the file of -T as a mail to an smtp URL
 --upload-flags LIST
                 mark the mail that -T adds to a mailbox at an imap URL
 -t NAME=VALUE   tell a telnet server something, as in TTYPE=vt100
Credentials and TLS
 -u USER:PASS    send credentials only to the original origin
 -n, --netrc     read the initial login from .netrc
 --digest        require a Digest challenge before sending credentials
 --ntlm          log in with NTLM
 --negotiate     log in with a ticket of Kerberos
 --oauth2-bearer TOKEN
                 send a bearer token
 --cacert FILE   trust the certificate authorities in FILE (--capath DIR)
 -E FILE, --key FILE
                 show the server a certificate, and prove it with the key
 -k              skip certificate checks (unsafe)
 --hsts FILE     remember which hosts want HTTPS
 --alt-svc FILE  remember where else a server gives its replies
 --ssl-reqd      demand TLS from an FTP server (--ssl only asks for it)
Connections
 --proto LIST    allow only the listed protocols, as in =https
 -x HOST:PORT    use an HTTP proxy (--noproxy LIST names exceptions)
 --socks5-hostname HOST:PORT
                 use a SOCKS proxy (also --socks4, --socks4a, --socks5)
 --unix-socket FILE
                 connect to a socket in the file system
 --interface NAME, --doh-url URL
                 start at this interface or address, or look up names
                 with DNS over HTTPS
 -4, -6          use only IPv4, or only IPv6
 --http1.1, --http2, --http3
                 speak this version of HTTP
 --connect-to, --resolve
                 connect somewhere else than the URL says
 -m, --connect-timeout SECONDS
                 limit the transfer, or the time to connect
 --limit-rate N, --rate N/m
                 transfer at most N bytes a second, or N URLs a minute
 --max-filesize N
                 refuse a larger file
 --retry N       try again after a passing failure
 -g, -N          keep braces in the URL, or do not buffer output
";
const VERSION: &str = "
Protocols: dict file ftp ftps gopher gophers http https imap imaps ipfs ipns ldap ldaps mqtt pop3 pop3s rtmp rtmps rtsp scp sftp smb smbs smtp smtps telnet tftp ws wss
Features: alt-svc AsynchDNS brotli GSS-API HSTS HTTP2 HTTP3 HTTPS-proxy IDN IPv6 Kerberos Largefile libz NTLM SPNEGO SSL TLS-SRP UnixSockets zstd
";
const MANUAL: &[u8] = include_bytes!("../../man/pages/man1/curl.1");

/// Print what `name` asks for. --help explains `next` if that is an option.
pub(crate) fn show(name: &str, next: Option<Text>) {
    let text = match name {
        "version" => {
            let line = bu_diag::version_line("curl", env!("CARGO_PKG_VERSION"));
            [line.to_string().as_bytes(), VERSION.as_bytes()].concat()
        }
        "manual" => page(MANUAL),
        "engine" => b"Build-time engines:\n  <none>\n".to_vec(),
        // The authorities come from the system, and none are built in.
        "dump-ca-embed" => Vec::new(),
        _ => match next.filter(|word| word.len() > 1 && word.starts_with(b"-")) {
            Some(word) => match section(MANUAL, word) {
                Some(text) => page(&text),
                None => {
                    console::say(b"Incorrect option name to show help for, see curl -h\n");
                    return;
                }
            },
            None => HELP.into(),
        },
    };
    let mut out = io::stdout();
    let _ = out.write_all(&text).and_then(|()| out.flush());
}

fn page(text: &[u8]) -> Vec<u8> {
    // Neither move text to the right margin nor cut words. The title of a
    // whole page sets these from the registers and the string.
    let width = console::columns().min(100);
    let settings = bu_roff::Settings {
        plain: true,
        man: true,
        registers: vec![
            ("LL".into(), format!("{width}n")),
            ("HY".into(), "0".into()),
        ],
        strings: vec![("AD".into(), "l".into())],
        ..Default::default()
    };
    let text = String::from_utf8_lossy(text);
    let document = ("curl.1".into(), format!(".ll {width}n\n.nh\n.ad l\n{text}"));
    let (text, _) = bu_roff::nroff(&settings, &[document], &mut io::sink());
    let start = text.iter().position(|b| *b != b'\n').unwrap_or(0);
    [text[start..].trim_ascii_end(), b"\n"].concat()
}

/// The paragraph of the manual about an option.
fn section(manual: &[u8], option: &[u8]) -> Option<Vec<u8>> {
    let text = String::from_utf8_lossy(manual);
    let option = String::from_utf8_lossy(option).into_owned();
    let about = |tag: &str| {
        let tag = tag.replace("\\-", "-").replace("\\fB", "");
        let mut words = tag.split([' ', ',', '"']);
        words.any(|word| word == option)
    };
    let part = text.split("\n.TP\n").skip(1).find(|part| {
        let tag = part.lines().next().unwrap_or_default();
        about(tag)
    })?;
    let part = part.split("\n.SH ").next()?;
    Some(format!(".TP\n{part}\n").into_bytes())
}

#[cfg(test)]
pub(crate) fn explains(option: &str) -> bool {
    section(MANUAL, option.as_bytes()).is_some()
}
#[test]
fn the_manual_explains_options() {
    let manual =
        b".SH A\n.TP\n.B \\-x, \\-\\-one WORD\nFirst.\n.TP\n.B \\-\\-two\nSecond.\n.SH B\nEnd.\n";
    assert_eq!(
        section(manual, b"--one").as_deref(),
        Some(&b".TP\n.B \\-x, \\-\\-one WORD\nFirst.\n"[..])
    );
    assert_eq!(
        section(manual, b"--two").as_deref(),
        Some(&b".TP\n.B \\-\\-two\nSecond.\n"[..])
    );
    assert!(section(manual, b"--three").is_none());
}
