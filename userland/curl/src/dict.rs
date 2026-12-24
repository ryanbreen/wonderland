//! dict:// (RFC 2229). A URL such as dict://HOST/d:WORD:DATABASE asks for one
//! command, and all that the server says is the output.
use super::{
    split,
    talk::{clean, Talk},
    trace,
    transfer::{sending, Try},
    Result,
};
use bu_http::url::Url;

/// What the server may count its clients by.
const CLIENT: &str = concat!("CLIENT curl ", env!("CARGO_PKG_VERSION"), "\r\n");

pub(crate) fn dict(this: &mut Try, url: &Url) -> Result<()> {
    let mut talk = Talk::open(this, url, "dict", false)?;
    talk.begin(this);
    let path = clean(url.path()).inspect_err(|_| talk.close(this))?;
    let path = path.strip_prefix(b"/").unwrap_or(&path);
    let mut send = || {
        let text = [CLIENT.as_bytes(), &command(path), b"\r\nQUIT\r\n"].concat();
        trace::sent(&text);
        this.info.asked = text.len() as u64;
        talk.give(&text).map_err(sending)?;
        match this.opts.has("head") {
            true => Ok(()),
            false => talk.rest(this),
        }
    };
    let result = send();
    talk.end(this, result)
}

/// The command that a path without its escapes stands for.
fn command(path: &[u8]) -> Vec<u8> {
    let (verb, rest) = split(path, b':');
    let mut parts = rest.split(|b| *b == b':');
    // An empty word is one that the user forgot.
    let mut part = |usual| {
        let own = parts.next().filter(|part| !part.is_empty());
        own.unwrap_or(usual)
    };
    match &verb.to_ascii_lowercase()[..] {
        _ if verb.len() == path.len() => path.to_vec(),
        b"m" | b"match" | b"find" => {
            let (word, database, way) = (part(b"default"), part(b"!"), part(b"."));
            [b"MATCH ", database, b" ", way, b" ", &quoted(word)].concat()
        }
        b"d" | b"define" | b"lookup" => {
            let (word, database) = (part(b"default"), part(b"!"));
            [b"DEFINE ", database, b" ", &quoted(word)].concat()
        }
        // Any other command has its words between colons.
        _ => {
            let word = |b: &u8| if *b == b':' { b' ' } else { *b };
            path.iter().map(word).collect()
        }
    }
}
/// A word whose special characters have a backslash (section 2.2).
fn quoted(word: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for &byte in word {
        if byte <= b' ' || matches!(byte, 127 | b'\'' | b'"' | b'\\') {
            out.push(b'\\');
        }
        out.push(byte);
    }
    out
}

#[test]
fn commands() {
    for (path, want) in [
        ("d:a", "DEFINE ! a"),
        ("Define:a b:c:9", "DEFINE c a\\ b"),
        ("m:it's:*", "MATCH * . it\\'s"),
        ("find::b:exact:9", "MATCH b exact default"),
        ("show:info:db", "show info db"),
        ("d", "d"),
        ("", ""),
    ] {
        assert_eq!(command(path.as_bytes()), want.as_bytes(), "{path}");
    }
}
