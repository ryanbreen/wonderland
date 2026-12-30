//! Lists of keys and certificates that are not good any more: making one, adding to one, and asking one.
use crate::{fatal, make, options::Options, print, shown, why, Exit, Result};
use bu_ssh::{
    certificate::{Certificate, MARK},
    file,
    key::{self, Print},
    log,
    revoked::{self, List},
    wire::Fields,
};
use std::{
    fs,
    io::{self, Read},
    path::Path,
};

/// Read the list in a file.
fn read(file: &Path) -> Result<Vec<u8>> {
    let name = file.display();
    fs::read(file).map_err(|error| fatal(&format!("Unable to load KRL {name}: {}", why(&error))))
}
fn parsed(file: &Path, text: &[u8]) -> Result<List> {
    let wrong = |why: &str| fatal(&format!("Invalid KRL file {}: {why}", file.display()));
    match List::read(text) {
        None => Err(wrong("KRL file has invalid magic number")),
        Some(list) => list.map_err(|_| wrong("it is damaged, or has entries of an unknown kind")),
    }
}

/// Make a list, or add to one, from files with keys or with lines that say more.
pub fn make(options: &Options) -> Result<()> {
    let none = || fatal("KRL generation requires an output file");
    let to = options.file.as_deref().ok_or_else(none)?;
    let mut list = match options.adds {
        true if !to.exists() => {
            return Err(fatal(&format!("KRL \"{}\" does not exist", to.display())));
        }
        true => parsed(to, &read(to)?)?,
        false => List {
            time: u64::try_from(bu_utmp::now()).unwrap_or(0),
            ..List::default()
        },
    };
    let wish = &options.wish;
    if !options.adds || wish.serial != 0 {
        list.number = wish.serial;
    }
    if let Some(comment) = &options.comment {
        list.comment = comment.clone();
    }
    // The authority of the certificates that a line names by their numbers or names. An empty one
    // is any.
    let authority = match wish.authority.as_os_str().as_encoded_bytes() {
        b"" => None,
        b"none" => Some(Vec::new()),
        _ => {
            let name = wish.authority.display();
            let failed = |why: &str| fatal(&format!("Cannot load CA public key {name}: {why}"));
            let found = file::public(&wish.authority).map_err(|error| failed(&why(&error)))?;
            let (own, _) = found.ok_or_else(|| failed("invalid format"))?;
            Some(key::bare(&own))
        }
    };
    for file in &wish.files {
        let mut text = Vec::new();
        let input = file.as_os_str() == "-";
        let name = match input {
            true => "(standard input)".into(),
            false => file.display().to_string(),
        };
        let done = match input {
            true => io::stdin().read_to_end(&mut text).map(drop),
            false => fs::read(file).map(|own| text = own),
        };
        done.map_err(|error| fatal(&format!("fopen {name}: {}", why(&error))))?;
        for (at, line) in text.split(|b| *b == b'\n').enumerate() {
            add(&mut list, line, authority.as_deref())
                .map_err(|why| fatal(&format!("{name}:{}: {why}", at + 1)))?;
        }
        if !options.quiet {
            print(&format!("Revoking from {name}\n"))?;
        }
    }
    let done = make::put(to, &list.write(), false);
    done.map_err(|error| fatal(&format!("write {}: {}", to.display(), why(&error))))
}
/// Add what a line says to a list.
fn add(list: &mut List, line: &[u8], authority: Option<&[u8]>) -> std::result::Result<(), String> {
    let line = line.split(|b| *b == b'#').next().unwrap_or_default();
    let line = line.trim_ascii();
    if line.is_empty() {
        return Ok(());
    }
    let after = |word: &str| {
        let (own, rest) = line.split_at_checked(word.len())?;
        own.eq_ignore_ascii_case(word.as_bytes())
            .then(|| rest.trim_ascii())
    };
    let whose = |what: &str| {
        authority.ok_or_else(|| {
            format!("revoking certificates by {what} requires specification of a CA key")
        })
    };
    if let Some(range) = after("serial:") {
        let (first, last) = serials(range)?;
        list.of(whose("serial number")?).take(first, last);
        return Ok(());
    }
    if let Some(name) = after("id:") {
        let names = &mut list.of(whose("key ID")?).names;
        names.insert(name.to_vec());
        return Ok(());
    }
    if let Some(print) = after("hash:") {
        list.sha256.insert(hash(print)?);
        return Ok(());
    }
    // How a line begins, and the bits of the hash that stands for the key.
    let ways = [("key:", 0), ("sha1:", 160), ("sha256:", 256)];
    let way = ways
        .iter()
        .find_map(|(word, bits)| Some((after(word)?, *bits)));
    let (text, bits) = way.map_or((line, None), |(text, bits)| (text, Some(bits)));
    let own = key::line(text).filter(|own| key::is_whole(own));
    let own = own.ok_or("invalid key: invalid format")?;
    let within = match Certificate::is(&own) {
        true => Some(Certificate::read(&own).map_err(|_| "invalid key: invalid format")?),
        false => {
            let kind = Fields(&own).string().unwrap_or_default();
            if kind.ends_with(MARK.as_bytes()) {
                let kind = shown(kind);
                return Err(format!("certificates of {kind} are not supported"));
            }
            None
        }
    };
    match (bits, within) {
        (None, Some(within)) => {
            let own = list.of(within.authority);
            // A certificate without a number is known by its name.
            match within.serial {
                0 => drop(own.names.insert(within.id.to_vec())),
                serial => own.take(serial, serial),
            }
        }
        (None | Some(0), within) => {
            let own = within.map_or(own.clone(), |within| within.key);
            list.keys.insert(own);
        }
        (Some(bits), within) => {
            let own = within.map_or(own.clone(), |within| within.key);
            let hash = bu_cipher::hash(bits, &own);
            let all = if bits == 160 {
                &mut list.sha1
            } else {
                &mut list.sha256
            };
            all.insert(hash);
        }
    }
    Ok(())
}
/// One serial number, or the first and the last one of a range.
fn serials(text: &[u8]) -> std::result::Result<(u64, u64), String> {
    let one = |text: &[u8]| {
        let wrong = || format!("invalid serial \"{}\"", shown(text));
        let digits = text.strip_prefix(b"+").unwrap_or(text);
        let hex = digits
            .strip_prefix(b"0x")
            .or_else(|| digits.strip_prefix(b"0X"));
        let (digits, base) = match (hex, digits) {
            (Some(hex), _) => (hex, 16),
            (None, [b'0', _, ..]) => (&digits[1..], 8),
            _ => (digits, 10),
        };
        let fits = |digit: &u8| char::from(*digit).is_digit(base);
        if digits.is_empty() || !digits.iter().all(fits) {
            return Err(wrong());
        }
        let digits = std::str::from_utf8(digits).map_err(|_| wrong())?;
        u64::from_str_radix(digits, base).map_err(|_| "serial out of range".to_owned())
    };
    let (first, last) = match text.iter().position(|b| *b == b'-').filter(|at| *at > 0) {
        Some(at) => {
            let (first, last) = (one(&text[..at])?, one(&text[at + 1..])?);
            if first >= last {
                return Err(format!("invalid serial range {first}:{last}"));
            }
            (first, last)
        }
        None => {
            let own = one(text)?;
            (own, own)
        }
    };
    if first == 0 {
        // Every certificate that was made without a number has this one.
        return Err("a certificate without a serial number needs id: and its key ID".into());
    }
    Ok((first, last))
}
/// The hash in a fingerprint.
fn hash(print: &[u8]) -> std::result::Result<Vec<u8>, String> {
    let digits = print
        .strip_prefix(b"SHA256:")
        .ok_or("unsupported hash algorithm")?;
    let digits = [digits, b"="].concat();
    let hash = bu_cipher::pem::decode(&digits).filter(|own| own.len() == 32);
    hash.ok_or_else(|| "decode hash failed: invalid format".into())
}

/// Print what is in a list, if -l asks for it, and say of each key whether the list has it.
pub fn ask(options: &Options) -> Result<()> {
    let none = || fatal("KRL checking requires an input file");
    let file = options.file.as_deref().ok_or_else(none)?;
    let text = read(file)?;
    let list = parsed(file, &text)?;
    if options.prints {
        print(&described(&list))?;
    }
    let mut good = true;
    for file in &options.wish.files {
        let name = file.display().to_string();
        let failed = |why: &str| fatal(&format!("Cannot load public key {name}: {why}"));
        let found = file::public(file).map_err(|error| failed(&why(&error)))?;
        let (own, comment) = found.ok_or_else(|| failed("invalid format"))?;
        let within = Certificate::read(&own).ok();
        let is = revoked::holds(&text, &key::bare(&own), within.as_ref());
        let is = is.map_err(|why| fatal(&format!("Invalid KRL file {name}: {why}")))?;
        let comment = comment.filter(|own| !own.is_empty());
        let comment = comment.unwrap_or_else(|| name.clone().into_bytes());
        let answer = if is { "REVOKED" } else { "ok" };
        print(&format!("{name} ({}): {answer}\n", shown(&comment)))?;
        good &= !is;
    }
    good.then_some(()).ok_or(Exit(1))
}
fn described(list: &List) -> String {
    let hex = |hash: &[u8]| -> String { hash.iter().map(|byte| format!("{byte:02x}")).collect() };
    let kind = |own: &[u8]| shown(Fields(own).string().unwrap_or_default());
    let time = i64::try_from(list.time).unwrap_or(i64::MAX);
    let time = match time < 1 << 40 {
        true => bu_utmp::date(&bu_utmp::zone(), time, "%Y%m%dT%H%M%S"),
        false => format!("0x{time:x}"),
    };
    let mut out = format!("# KRL version {}\n# Generated at {time}\n", list.number);
    if !list.comment.is_empty() {
        out += &format!("# Comment: {}\n", shown(&list.comment));
    }
    out.push('\n');
    for own in &list.keys {
        out += &format!("hash: {} # {}\n", Print::USUAL.text(own), kind(own));
    }
    for own in &list.sha256 {
        out += &format!("hash: SHA256:{}\n", hex(own));
    }
    for own in &list.sha1 {
        out += &format!("# hash SHA1:{}\n", hex(own));
    }
    for (authority, own) in &list.authorities {
        out += &match authority.is_empty() {
            true => "\n# Wildcard CA\n".into(),
            false => {
                let print = Print::USUAL.text(authority);
                format!("\n# CA key {} {print}\n", kind(authority))
            }
        };
        for (first, last) in own.serials() {
            out += &match first == last {
                true => format!("serial: {first}\n"),
                false => format!("serial: {first}-{last}\n"),
            };
        }
        for name in &own.names {
            out += &format!("id: {}\n", shown(name));
        }
    }
    log::debug(&format!("KRL version {} generated at {time}", list.number));
    out
}
