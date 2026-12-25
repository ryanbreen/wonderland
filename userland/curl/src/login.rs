//! Who the user is for a server: -u, the .netrc file, or the URL.
use super::{split, transfer::held, Error, Options, Result, BAD};
use bu_http::{auth::Login, url::Url};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, BufRead, Write},
    os::{fd::AsFd, unix::ffi::OsStrExt},
    path::PathBuf,
    sync::Mutex,
};

/// Only one transfer at a time asks the user something. Otherwise the end of one
/// answer would show what the user types for the next.
static ASKS: Mutex<()> = Mutex::new(());

/// Ask for the password of someone at a server or a proxy.
pub(crate) fn password(whose: &str, user: &[u8]) -> io::Result<Vec<u8>> {
    let _turn = held(&ASKS);
    let user = String::from_utf8_lossy(user);
    let mut text = hidden(&format!("Enter {whose} password for user '{user}':"), false)?;
    if text.last() == Some(&b'\n') {
        text.pop();
    }
    Ok(text)
}
/// The password of a private key, which the terminal itself asks for, wherever
/// the messages go. Input that ends before its line does is asked for once more.
pub(crate) fn phrase() -> Option<Vec<u8>> {
    let _turn = held(&ASKS);
    let mut lines = (0..2).map_while(|_| hidden("Enter PEM pass phrase:", true).ok());
    lines.find_map(|text| Some(text.strip_suffix(b"\n")?.to_vec()))
}
/// Read a line without showing it, from the terminal if there is one. `there` asks
/// for it there too, and not with the messages.
fn hidden(ask: &str, there: bool) -> io::Result<Vec<u8>> {
    let Ok(tty) = File::options().read(true).write(there).open("/dev/tty") else {
        // What follows the line can be the data of an upload, so one byte at a
        // time comes, and the rest stays where it is.
        let input = File::from(io::stdin().as_fd().try_clone_to_owned()?);
        let mut input = io::BufReader::with_capacity(1, input);
        return answer(ask, &mut io::stderr(), &mut input);
    };
    let saved = bu_sys::terminal_attributes(tty.as_fd())?;
    let mut hidden = saved;
    hidden.c_lflag &= !bu_sys::screen::ECHO;
    bu_sys::set_terminal_attributes(tty.as_fd(), bu_sys::terminal::TCSAFLUSH, &hidden)?;
    let mut input = io::BufReader::new(&tty);
    let text = match there {
        true => answer(ask, &mut &tty, &mut input),
        false => answer(ask, &mut io::stderr(), &mut input),
    };
    bu_sys::set_terminal_attributes(tty.as_fd(), bu_sys::terminal::TCSANOW, &saved)?;
    text
}
fn answer(ask: &str, out: &mut impl Write, input: &mut impl BufRead) -> io::Result<Vec<u8>> {
    out.write_all(ask.as_bytes())?;
    let mut text = Vec::new();
    input.read_until(b'\n', &mut text)?;
    out.write_all(b"\n")?;
    Ok(text)
}

/// The user and the password for a server.
pub(crate) fn find(opts: &Options, url: &Url) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
    if let Some(user) = opts.get("user") {
        let (user, secret) = split(user, b':');
        return Ok(Some((user.to_vec(), secret.to_vec())));
    }
    unasked(opts, url)
}
/// The same without -u: what the URL or the .netrc file has.
fn unasked(opts: &Options, url: &Url) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
    let own = url.login.as_deref().map(|login| {
        let decode = bu_http::url::decode;
        let (user, secret) = split(login, b':');
        (decode(user), decode(secret))
    });
    if opts.has("netrc-optional") && own.is_some() {
        return Ok(own);
    }
    Ok(listed(opts, url)?.or(own))
}
/// What the .netrc file has for a server, if the options ask for the file.
fn listed(opts: &Options, url: &Url) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
    Ok(asked(opts)?.and_then(|text| credentials(&text, &url.host)))
}
/// The .netrc file, if the options ask for it.
pub(crate) fn asked(opts: &Options) -> Result<Option<Vec<u8>>> {
    let optional = opts.has("netrc-optional");
    let named = opts.get("netrc-file");
    if !optional && !opts.has("netrc") && named.is_none() {
        return Ok(None);
    }
    let path = named.map(|p| PathBuf::from(OsStr::from_bytes(p)));
    let path = path.or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".netrc")));
    match path.and_then(|path| std::fs::read(path).ok()) {
        Some(text) => Ok(Some(text)),
        None if optional => Ok(None),
        None => Err((26, ".netrc error: no such file")),
    }
}
/// Refuse a URL whose login has control characters, as the original does for some protocols.
/// Where -u counts instead, it goes out as it is.
pub(crate) fn printable(opts: &Options, url: &Url) -> Result<()> {
    let own = url.login.as_deref().filter(|_| !opts.has("user"));
    match own.is_some_and(|own| bu_http::url::decode(own).iter().any(|b| *b < b' ')) {
        true => Err(super::talk::URL),
        false => Ok(()),
    }
}
pub(crate) fn login(opts: &Options, url: &Url) -> Result<Option<Login>> {
    made(find(opts, url)?)
}
/// The login for a server that a redirect names. The one of -u goes there only
/// with --location-trusted. Any other belongs to the first server, but the
/// .netrc file can have one for this server too.
pub(crate) fn beyond(opts: &Options, url: &Url) -> Result<Option<Login>> {
    if opts.get("user").is_none() {
        return made(listed(opts, url)?);
    }
    if opts.has("location-trusted") {
        return login(opts, url);
    }
    Ok(None)
}
/// The same for a server of another protocol, where a URL can have a login.
pub(crate) fn other(opts: &Options, url: &Url) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
    match opts.has("location-trusted") {
        true => find(opts, url),
        false => unasked(opts, url),
    }
}
/// The login of `other` for HTTP.
pub(crate) fn strange(opts: &Options, url: &Url) -> Result<Option<Login>> {
    made(other(opts, url)?)
}
/// A login as a URL has it.
pub(crate) fn written(login: &Login) -> Vec<u8> {
    let coded = |text: &[u8]| {
        let mut out = Vec::new();
        for &byte in text {
            match byte {
                b'-' | b'.' | b'_' | b'~' => out.push(byte),
                _ if byte.is_ascii_alphanumeric() => out.push(byte),
                _ => out.extend(format!("%{byte:02x}").bytes()),
            }
        }
        out
    };
    let mut out = coded(&login.user);
    if !login.password.is_empty() {
        out.push(b':');
        out.extend(coded(&login.password));
    }
    out
}
fn made(found: Option<(Vec<u8>, Vec<u8>)>) -> Result<Option<Login>> {
    let Some((user, secret)) = found else {
        return Ok(None);
    };
    let text = |bytes: &[u8]| Some(OsStr::from_bytes(bytes).to_owned());
    Login::new(None, text(&user).as_ref(), text(&secret).as_ref()).map_err(|_| BAD)
}

/// Ask for the passwords that the options leave out.
pub(crate) fn complete(opts: &mut Options) -> Result<()> {
    const UNREAD: Error = (2, "cannot read a password");
    for (option, whose) in [("user", "host"), ("proxy-user", "proxy")] {
        let Some(user) = opts.get(option) else {
            continue;
        };
        if user.contains(&b':') || option == "user" && opts.has("oauth2-bearer") {
            continue;
        }
        let secret = password(whose, user).map_err(|_| UNREAD)?;
        opts.set(option, [user, b":", &secret].concat());
    }
    Ok(())
}

fn token(data: &mut &[u8]) -> Option<Vec<u8>> {
    loop {
        *data = data.trim_ascii_start();
        if !data.starts_with(b"#") {
            break;
        }
        *data = split(data, b'\n').1;
    }
    if data.is_empty() {
        return None;
    }
    if let Some(mut s) = data.strip_prefix(b"\"") {
        let mut result = Vec::new();
        while let Some((&ch, tail)) = s.split_first() {
            s = tail;
            match ch {
                b'"' => {
                    *data = s;
                    return Some(result);
                }
                b'\\' => {
                    let (&ch, tail) = s.split_first()?;
                    s = tail;
                    result.push(match ch {
                        b'n' => 10,
                        b'r' => 13,
                        b't' => 9,
                        _ => ch,
                    });
                }
                _ => result.push(ch),
            }
        }
        *data = &[];
        return None;
    }
    let end = data
        .iter()
        .position(u8::is_ascii_whitespace)
        .unwrap_or(data.len());
    let (word, tail) = data.split_at(end);
    *data = tail;
    Some(word.to_vec())
}
fn credentials(mut data: &[u8], host: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut selected = false;
    let mut login = None;
    let mut password = None;
    while let Some(key) = token(&mut data) {
        match key.as_slice() {
            b"machine" | b"default" => {
                selected = key == b"default" || token(&mut data)?.eq_ignore_ascii_case(host);
                login = None;
                password = None;
            }
            b"login" => login = Some(token(&mut data)?),
            b"password" => password = Some(token(&mut data)?),
            b"account" => {
                token(&mut data)?;
            }
            b"macdef" => {
                token(&mut data)?;
                data = split(data, b'\n').1;
                while !data.is_empty() {
                    let (line, rest) = split(data, b'\n');
                    data = rest;
                    if line.trim_ascii().is_empty() {
                        break;
                    }
                }
            }
            _ => return None,
        }
        if selected && login.is_some() && password.is_some() {
            return Some((login?, password?));
        }
    }
    None
}

#[test]
fn netrc_records_do_not_mix() {
    let data = b"machine other login xx password other\nmachine first login n\xff password \"two words\"\nmachine last login z";
    assert_eq!(
        credentials(data, b"FIRST").unwrap(),
        (b"n\xff".to_vec(), b"two words".to_vec())
    );
    assert!(credentials(data, b"last").is_none());
}
