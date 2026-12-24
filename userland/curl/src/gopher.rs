//! gopher:// and gophers:// (RFC 1436, with the URLs of RFC 4266). The request
//! is one line, and what the server sends until it ends the connection is the
//! output.
use super::{
    output::FULL,
    talk::{Talk, URL},
    transfer::{held, sending, Try},
    Result,
};
use bu_http::url::{decode, Url};
use std::io::Write;

pub(crate) fn gopher(this: &mut Try, url: &Url, name: &'static str) -> Result<()> {
    let mut talk = Talk::open(this, url, name, name == "gophers")?;
    talk.begin(this);
    let line = selector(&url.target).inspect_err(|_| talk.close(this))?;
    let line = [&line[..], b"\r\n"].concat();
    let mut send = || {
        this.info.asked = line.len() as u64;
        talk.give(&line).map_err(sending)?;
        // The reference takes the request for a header.
        if let Some(file) = &mut *held(&this.job.plan.dump) {
            file.write_all(&line).map_err(|_| FULL)?;
        }
        match this.opts.has("head") {
            true => Ok(()),
            false => talk.rest(this),
        }
    };
    let result = send();
    talk.end(this, result)
}

/// What the server gets for the path and the query of a URL. A slash and the
/// type of the document come first, and are not a part of it.
fn selector(target: &[u8]) -> Result<Vec<u8>> {
    // A query without text is none.
    let bare = target.strip_suffix(b"?");
    let target = bare.filter(|path| !path.contains(&b'?')).unwrap_or(target);
    let text = decode(target.get(2..).unwrap_or_default());
    // The reference sends the end of a line (section 2.1 of RFC 4266 allows
    // none), so a URL can hold requests for a server of another protocol.
    match text.iter().any(|b| matches!(b, 0 | b'\r' | b'\n')) {
        true => Err(URL),
        false => Ok(text),
    }
}

#[test]
fn selectors() {
    for (target, want) in [
        ("/", Some("")),
        ("/1", Some("")),
        ("/0/a%20b?c", Some("/a b?c")),
        ("/7/s%09word", Some("/s\tword")),
        ("/0/a?", Some("/a")),
        ("/0/a??", Some("/a??")),
        ("/0/a%0d%0aFLUSHALL", None),
        ("/0%00", None),
    ] {
        let own = selector(target.as_bytes()).ok();
        assert_eq!(own.as_deref(), want.map(str::as_bytes), "{target}");
    }
}
