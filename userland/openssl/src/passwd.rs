//! `openssl passwd` (openssl-passwd(1ssl)): the hash of a password for /etc/shadow or for a web
//! server.
use super::{
    args::{Any, Args, Asked, Flag, Rest, Row, SOURCES},
    fail,
    files::{self, Out},
    keys::Secret,
    Result,
};
use std::{ffi::OsString, os::unix::ffi::OsStrExt};

const OPTIONS: &[Row] = &[
    ("6", Flag, "SHA-512, as Linux has it"),
    ("5", Flag, "SHA-256"),
    ("1", Flag, "MD5, as it is done without any of these"),
    ("apr1", Flag, "the MD5 of web servers"),
    ("aixmd5", Flag, "the MD5 of AIX"),
    ("salt", Any("TEXT"), "take this salt, and not a random one"),
    ("in", Any("FILE"), "each line of this file is a password"),
    ("stdin", Flag, "each line of standard input is one"),
    ("noverify", Flag, "ask for a password only once"),
    ("quiet", Flag, "do not tell of a password that is too long"),
    ("table", Flag, "show the password beside its hash"),
    ("reverse", Flag, "show it behind the hash"),
];
/// More bytes of a password do not count.
const MOST: usize = 256;

pub fn main(args: &[OsString]) -> Result<()> {
    let tables = &[OPTIONS, SOURCES];
    let own = match Args::read("passwd", tables, Rest::None, usize::MAX, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Show the hash of each password, or of one that you type.";
            return super::help("passwd [OPTION]... [PASSWORD]...", about, tables);
        }
    };
    let methods = ["6", "5", "1", "apr1", "aixmd5"];
    let mut found = methods.iter().filter(|name| own.has(name));
    let method = *found.next().unwrap_or(&"1");
    let places = [own.has("in"), own.has("stdin"), !own.rest.is_empty()];
    if found.next().is_some() || places.iter().filter(|own| **own).count() > 1 {
        return Err(own.usage());
    }
    let salt = own.text("salt");
    if salt.is_some() && places.iter().all(|own| !own) && own.has("in") {
        return Err(own.usage());
    }
    let mut out = Out::standard();
    let mut one = |password: &[u8]| {
        let short = &password[..password.len().min(MOST)];
        if short.len() < password.len() && !own.has("quiet") {
            bu_sys::eprintln!("Warning: truncating password to {MOST} characters");
        }
        let Some(hash) = hash(method, short, salt.as_deref())? else {
            return fail("Error computing password hash");
        };
        match (own.has("table"), own.has("reverse")) {
            (true, false) => {
                out.add(short);
                out.line(format!("\t{hash}"));
            }
            (true, true) => {
                out.add(format!("{hash}\t"));
                out.line(short);
            }
            _ => out.line(hash),
        }
        Ok(())
    };
    if own.has("in") || own.has("stdin") {
        let path = own.value("in");
        let text = files::read(path).or_else(|e| {
            let (name, why) = (super::keys::shown(path), bu_diag::file_error(&e));
            fail(format!("Can't open \"{name}\" for reading, {why}"))
        })?;
        let text = Secret(text);
        let lines = text.0.strip_suffix(b"\n").unwrap_or(&text.0);
        if !text.0.is_empty() {
            lines.split(|b| *b == b'\n').try_for_each(&mut one)?;
        }
    } else if own.rest.is_empty() {
        one(&files::ask("Password: ", !own.has("noverify"))?.0)?;
    } else {
        own.rest.iter().try_for_each(|own| one(own.as_bytes()))?;
    }
    out.close()
}

/// None for a salt that the method cannot have.
fn hash(method: &str, password: &[u8], salt: Option<&str>) -> Result<Option<String>> {
    let size = if ["5", "6"].contains(&method) { 16 } else { 8 };
    let fresh;
    let salt = match salt {
        Some(own) => own,
        None => {
            fresh = bu_crypt::salt().map_err(|_| super::make::no_random())?;
            &fresh[..size]
        }
    };
    let cut = |text: &str| text.chars().take(size).collect::<String>();
    if size == 8 {
        let name = match method {
            "apr1" => "$apr1$",
            "aixmd5" => "",
            _ => "$1$",
        };
        return Ok(bu_crypt::md5(name, password, &cut(salt)));
    }
    // A number of rounds outside of the bounds is the nearest one inside.
    let told = salt
        .strip_prefix("rounds=")
        .and_then(|own| own.split_once('$'));
    let setting = match told.map(|(rounds, own)| (rounds.parse::<u64>(), own)) {
        Some((Ok(rounds), own)) => {
            format!("rounds={}${}", rounds.clamp(1000, 999_999_999), cut(own))
        }
        _ => cut(salt),
    };
    Ok(bu_crypt::hash(password, &format!("${method}${setting}")).ok())
}
