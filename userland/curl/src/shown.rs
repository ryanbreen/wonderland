//! What -v, --trace, and -w tell about TLS: the messages of the handshake, what
//! the two sides agreed on, the certificates, and the names of errors.
use crate::report::Report;
use crate::trace;
use crate::{message, Error};
use bu_tls::{Fault, Met, Naming, Piece, Sheet, Version};
use std::io;

fn version(version: Version) -> &'static str {
    match version {
        Version::Tls10 => "TLSv1.0",
        Version::Tls11 => "TLSv1.1",
        Version::Tls12 => "TLSv1.2",
        Version::Tls13 => "TLSv1.3",
    }
}

/// A part of a record that goes out or came in.
pub(crate) fn piece(out: bool, spoken: Version, piece: Piece, data: &[u8]) {
    if trace::hushed() {
        return;
    }
    let kind = |names: &[(u8, &'static str)], code: u8| {
        let own = names.iter().find(|(own, _)| *own == code);
        own.map_or("Unknown", |(_, name)| *name)
    };
    let first = data.first().copied().unwrap_or_default();
    let text = match piece {
        Piece::Header | Piece::Kind => None,
        Piece::Change => Some(format!("TLS change cipher, Change cipher spec ({first}):")),
        Piece::Message => {
            let name = kind(&MESSAGES, first);
            Some(format!("TLS handshake, {name} ({first}):"))
        }
        Piece::Alert => {
            let code = data.get(1).copied().unwrap_or_default();
            let own = ALERTS.iter().find(|(own, ..)| *own == code);
            let name = own.map_or("unknown", |(_, name, _)| *name);
            let number = u16::from_be_bytes([first, code]);
            Some(format!("TLS alert, {name} ({number}):"))
        }
    };
    if let Some(text) = text {
        let way = if out { "OUT" } else { "IN" };
        trace::info(&format!("{} ({way}), {text}", version(spoken)));
    }
    trace::sealed(out, data);
}
/// The names of the handshake messages.
const MESSAGES: [(u8, &str); 15] = [
    (0, "Hello request"),
    (1, "Client hello"),
    (2, "Server hello"),
    (4, "Newsession Ticket"),
    (5, "End of early data"),
    (8, "Encrypted Extensions"),
    (11, "Certificate"),
    (12, "Server key exchange"),
    (13, "Request CERT"),
    (14, "Server finished"),
    (15, "CERT verify"),
    (16, "Client key exchange"),
    (20, "Finished"),
    (22, "Certificate Status"),
    (24, "Key update"),
];
/// The names of the alerts, on their own and as errors.
const ALERTS: [(u8, &str, &str); 34] = [
    (0, "close notify", ""),
    (10, "unexpected message", "ssl/tls alert unexpected message"),
    (20, "bad record mac", "ssl/tls alert bad record mac"),
    (21, "decryption failed", "tlsv1 alert decryption failed"),
    (22, "record overflow", "tlsv1 alert record overflow"),
    (
        30,
        "decompression failure",
        "ssl/tls alert decompression failure",
    ),
    (40, "handshake failure", "ssl/tls alert handshake failure"),
    (41, "no certificate", "ssl/tls alert no certificate"),
    (42, "bad certificate", "ssl/tls alert bad certificate"),
    (
        43,
        "unsupported certificate",
        "ssl/tls alert unsupported certificate",
    ),
    (
        44,
        "certificate revoked",
        "ssl/tls alert certificate revoked",
    ),
    (
        45,
        "certificate expired",
        "ssl/tls alert certificate expired",
    ),
    (
        46,
        "certificate unknown",
        "ssl/tls alert certificate unknown",
    ),
    (47, "illegal parameter", "ssl/tls alert illegal parameter"),
    (48, "unknown CA", "tlsv1 alert unknown ca"),
    (49, "access denied", "tlsv1 alert access denied"),
    (50, "decode error", "tlsv1 alert decode error"),
    (51, "decrypt error", "tlsv1 alert decrypt error"),
    (60, "export restriction", "tlsv1 alert export restriction"),
    (70, "protocol version", "tlsv1 alert protocol version"),
    (
        71,
        "insufficient security",
        "tlsv1 alert insufficient security",
    ),
    (80, "internal error", "tlsv1 alert internal error"),
    (86, "unknown", "tlsv1 alert inappropriate fallback"),
    (90, "user canceled", "tlsv1 alert user cancelled"),
    (100, "no renegotiation", "tlsv1 alert no renegotiation"),
    (109, "unknown", "tlsv13 alert missing extension"),
    (110, "unsupported extension", "tlsv1 unsupported extension"),
    (
        111,
        "certificate unobtainable",
        "tlsv1 certificate unobtainable",
    ),
    (112, "unrecognized name", "tlsv1 unrecognized name"),
    (
        113,
        "bad certificate status response",
        "tlsv1 bad certificate status response",
    ),
    (
        114,
        "bad certificate hash value",
        "tlsv1 bad certificate hash value",
    ),
    (
        115,
        "unknown PSK identity",
        "tlsv1 alert unknown psk identity",
    ),
    (116, "unknown", "tlsv13 alert certificate required"),
    (
        120,
        "no application protocol",
        "tlsv1 alert no application protocol",
    ),
];

/// An error of TLS by the number and the name that the original has for it.
/// None for one that is not about TLS.
fn named(error: &io::Error) -> Option<String> {
    let cut = || (0x126, "unexpected eof while reading".to_string());
    let (number, name) = match Fault::of(error) {
        Some(Fault::Cut) => cut(),
        Some(Fault::Alert(0)) => return Some("error:00000000:lib(0)::reason(0)".into()),
        Some(Fault::Alert(code)) => {
            let number = 1000 + u32::from(code);
            let own = ALERTS.iter().find(|(own, ..)| *own == code);
            match own {
                Some((_, _, name)) => (number, (*name).to_string()),
                None => (number, format!("reason({number})")),
            }
        }
        Some(Fault::Foreign) => (0x10b, "wrong version number".into()),
        Some(Fault::Version) => (0x102, "unsupported protocol".into()),
        Some(Fault::Curve) => (0x17a, "wrong curve".into()),
        Some(Fault::Field) => (0x18a, "dh key too small".into()),
        Some(Fault::NoGroup) => (0x127, "no suitable groups".into()),
        Some(Fault::NoSuite) => (0xb5, "no ciphers available".into()),
        Some(Fault::Group) => (0xf1, "insufficient security".into()),
        Some(Fault::NoScheme) => (0x76, "no suitable signature algorithm".into()),
        Some(Fault::Unexpected) => (0xf4, "unexpected message".into()),
        // curl asks for neither of the last two.
        Some(Fault::Untrusted(_) | Fault::Extended | Fault::Outside) => return None,
        None => match error.kind() {
            io::ErrorKind::UnexpectedEof => cut(),
            io::ErrorKind::InvalidData => return Some(error.to_string()),
            _ => return None,
        },
    };
    Some(format!("error:0A{number:06X}:SSL routines::{name}"))
}
/// The server broke off in the middle of the handshake. `failed` tells that.
pub(crate) const RESET: Error = (35, "Recv failure: Connection reset by peer");
/// The error of a handshake that failed.
pub(crate) fn failed(error: &io::Error) -> Option<Error> {
    // Two alerts say that the certificate of this side is why.
    match Fault::of(error) {
        Some(Fault::Alert(45)) => return Some((60, "SSL certificate verification failed")),
        Some(Fault::Alert(116)) => {
            return Some(message(98, format!("TLS cert problem: {}", named(error)?)))
        }
        _ => {}
    }
    if error.kind() == io::ErrorKind::ConnectionReset {
        trace::info(RESET.1);
        trace::info("TLS connect error: error:00000000:lib(0)::reason(0)");
        return Some(RESET);
    }
    Some(message(35, format!("TLS connect error: {}", named(error)?)))
}
/// The error of a connection whose TLS broke later on.
pub(crate) fn broken(error: &io::Error) -> Option<Error> {
    Fault::of(error)?;
    let code = named(error)?;
    let text = format!("OpenSSL SSL_read: OpenSSL/3.5.10: {code}, errno 0");
    Some(message(56, text))
}

/// Say what the two sides agreed on.
pub(crate) fn agreed(met: &Met, protocols: bool, early: bool) {
    let (suite, group, kind) = met.agreed();
    let own = match met.version() {
        Version::Tls10 => "TLSv1",
        newer => version(newer),
    };
    trace::info(&format!(
        "SSL connection using {own} / {suite} / {group} / {kind}"
    ));
    match met.protocol() {
        Some(name) if early => {
            let name = String::from_utf8_lossy(name);
            trace::info(&format!("ALPN: server confirmed to use '{name}'"));
        }
        Some(name) => {
            let name = String::from_utf8_lossy(name);
            trace::info(&format!("ALPN: server accepted {name}"));
        }
        None if protocols => {
            trace::info("ALPN: server did not agree on a protocol. Uses default.");
        }
        None => {}
    }
}
fn line(title: &str, value: &[u8]) {
    trace::note(&[title.as_bytes(), value].concat());
}
/// What became of the bytes that went ahead of the handshake.
pub(crate) fn early(taken: usize) {
    if taken > 0 {
        trace::info(&format!("Server accepted {taken} bytes of TLS early data."));
    } else {
        trace::info("Server rejected TLS early data.");
    }
}
/// Say whose certificate the other end has, up to its name.
pub(crate) fn subject(sheet: Option<&Sheet>, proxy: bool) {
    let title = if proxy { "Proxy" } else { "Server" };
    trace::info(&format!("{title} certificate:"));
    if let Some(sheet) = sheet {
        line(" subject: ", &sheet.subject);
        trace::info(&format!(" start date: {}", sheet.start));
        trace::info(&format!(" expire date: {}", sheet.end));
    }
}
/// Say which name of the certificate is that of the server, or that none is.
pub(crate) fn matched(naming: &Naming, host: &[u8]) {
    let host = String::from_utf8_lossy(host);
    let text = |name: &[u8]| String::from_utf8_lossy(name).into_owned();
    trace::info(&match naming {
        Naming::Host(name) => {
            let name = text(name);
            format!(" subjectAltName: host \"{host}\" matched cert's \"{name}\"")
        }
        Naming::Address => {
            format!(" subjectAltName: host \"{host}\" matched cert's IP address!")
        }
        Naming::Common(name) => format!(" common name: {} (matched)", text(name)),
        Naming::Unlike => format!(" subjectAltName does not match hostname {host}"),
        Naming::Uncommon(_) | Naming::Nameless => return,
    });
}
/// Say who vouches for the certificate. `trouble` is why no one does, for a
/// user who does not mind.
pub(crate) fn issuer(met: &Met, sheet: Option<&Sheet>, trouble: Option<u8>) {
    if let Some(sheet) = sheet {
        line(" issuer: ", &sheet.issuer);
    }
    trace::info(&match trouble {
        None | Some(0) => " SSL certificate verify ok.".into(),
        Some(code) => {
            let text = bu_tls::Reason::Path(code).text();
            format!(" SSL certificate verify result: {text} ({code}), continuing anyway.")
        }
    });
    for (level, raw) in met.path().iter().enumerate() {
        let Some(sheet) = Sheet::read(raw) else {
            continue;
        };
        let (kind, size, strength) = sheet.key.unwrap_or_default();
        trace::info(&format!(
            "  Certificate level {level}: Public key type {kind} ({size}/{strength} Bits/secBits), \
             signed using {}",
            sheet.algorithm
        ));
    }
}

/// The certificates as the variable "certs" of -w has them.
pub(crate) fn certificates(info: &Report) -> Vec<u8> {
    let mut out = Vec::new();
    for raw in &info.certificates {
        let sheet = Sheet::read(raw);
        for (name, value) in sheet.map(|sheet| sheet.fields).unwrap_or_default() {
            out.extend([name.as_bytes(), b":", &value, b"\n"].concat());
        }
        out.extend(b"-----BEGIN CERTIFICATE-----\n");
        for row in bu_http::auth::base64(raw).chunks(64) {
            out.extend(row);
            out.push(b'\n');
        }
        out.extend(b"-----END CERTIFICATE-----\n");
    }
    out
}

#[test]
fn errors_have_the_names_of_the_original() {
    let shown = |fault: Fault| failed(&fault.into()).unwrap();
    for (fault, status, text) in [
        (
            Fault::Alert(40),
            35,
            "TLS connect error: error:0A000410:SSL routines::ssl/tls alert handshake failure",
        ),
        (
            Fault::Alert(200),
            35,
            "TLS connect error: error:0A0004B0:SSL routines::reason(1200)",
        ),
        (Fault::Alert(45), 60, "SSL certificate verification failed"),
        (
            Fault::Foreign,
            35,
            "TLS connect error: error:0A00010B:SSL routines::wrong version number",
        ),
    ] {
        assert_eq!(shown(fault), (status, text));
    }
    let end = io::ErrorKind::UnexpectedEof.into();
    let text = "TLS connect error: error:0A000126:SSL routines::unexpected eof while reading";
    assert_eq!(failed(&end), Some((35, text)));
}
