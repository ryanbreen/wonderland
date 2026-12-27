//! Public keys as people compare them: fingerprints, their pictures, words, and records of DNS.
use crate::{beside, fatal, options::Options, print, shown, wanted, why, Result};
use bu_ssh::{
    key::{self, title, Print},
    log, sealed, Key, Kind,
};
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

/// A key of a file, and what stands beside it.
pub struct Found {
    pub key: Vec<u8>,
    pub note: String,
}
/// The key of a line, whose comment can be empty. Without one, what is before the key counts, as
/// the names in a file of known hosts.
fn found(line: &[u8]) -> Option<Found> {
    let line = line.trim_ascii_start();
    let (key, before, comment) = match key::entry(line) {
        Some((key, comment)) => (key, &[][..], comment),
        None => {
            let at = end_of_word(line);
            let (key, comment) = key::entry(&line[at..])?;
            (key, &line[..at], comment)
        }
    };
    let note = if comment.is_empty() { before } else { comment };
    Some(Found {
        key,
        note: shown(note),
    })
}
/// Where the first word ends, in which quotes can hold spaces.
fn end_of_word(line: &[u8]) -> usize {
    let mut quoted = false;
    let mut escaped = false;
    let end = line.iter().position(|b| {
        match b {
            b'"' if !escaped => quoted = !quoted,
            b' ' | b'\t' if !quoted => return true,
            _ => {}
        }
        escaped = *b == b'\\' && !escaped;
        false
    });
    end.unwrap_or(line.len())
}
fn read(file: &Path) -> io::Result<Vec<u8>> {
    if file.as_os_str() == "-" {
        let mut text = Vec::new();
        io::stdin().read_to_end(&mut text)?;
        return Ok(text);
    }
    fs::read(file)
}
/// All public keys of a file.
fn all(options: &Options) -> Result<Vec<Found>> {
    let file = wanted(options)?;
    let name = match file.as_os_str() == "-" {
        true => "(stdin)".to_owned(),
        false => file.display().to_string(),
    };
    if name != "(stdin)" {
        if let Err(error) = file.metadata() {
            return Err(fatal(&format!("ssh-keygen: {name}: {}", why(&error))));
        }
        // Beside a private key is the file of its public one.
        let public = beside(&file, ".pub");
        if let Some(mut found) = fs::read(&public).ok().and_then(|text| first(&text)) {
            if found.note.is_empty() {
                found.note = public.display().to_string();
            }
            return Ok(vec![found]);
        }
    }
    let mut text = read(&file).unwrap_or_default();
    let mut found = Vec::new();
    for (at, line) in text.split(|b| *b == b'\n').enumerate() {
        let line = line.trim_ascii_start();
        if line.is_empty() || line.starts_with(b"#") {
            continue;
        }
        match self::found(line) {
            Some(mut own) => {
                if own.note.is_empty() {
                    own.note = "no comment".into();
                }
                found.push(own);
            }
            None => log::debug(&format!("{name}:{}: not a public key", at + 1)),
        }
    }
    if found.is_empty() {
        found.extend(private(&text));
    }
    bu_sys::wipe(&mut text);
    match found.is_empty() {
        true => Err(fatal(&format!("{name} is not a public key file."))),
        false => Ok(found),
    }
}
/// The public half of a private key, as far as no passphrase hides it.
fn private(text: &[u8]) -> Option<Found> {
    let none = || "no comment".to_owned();
    Some(match Key::read(text, None) {
        Ok(key) => Found {
            key: key.public().to_vec(),
            note: key.comment().map_or_else(none, shown),
        },
        Err(_) => Found {
            key: sealed::public(text)?,
            note: none(),
        },
    })
}
/// The first public key of a text.
pub fn first(text: &[u8]) -> Option<Found> {
    key::lines(text).find_map(found)
}
/// The public key that goes with the name of a file: the one beside it, or the one in it.
pub fn public(file: &Path) -> Result<Option<Vec<u8>>> {
    let own = fs::read(beside(file, ".pub")).ok();
    if let Some(found) = own.and_then(|text| first(&text)) {
        return Ok(Some(found.key));
    }
    let mut text = fs::read(file)
        .map_err(|error| fatal(&format!("ssh-keygen: {}: {}", file.display(), why(&error))))?;
    let found = first(&text).or_else(|| private(&text));
    bu_sys::wipe(&mut text);
    Ok(found.map(|found| found.key))
}

pub fn prints(options: &Options) -> Result<()> {
    for Found { key, note } in all(options)? {
        print(&format!("{}\n", options.print.line(&key, &note)))?;
        if options.loud {
            print(&art(options.print, &key))?;
        }
    }
    Ok(())
}

/// The walk of "The drunken bishop" (Loss, Limmer, and von Gernler, 2009), who goes over the tiles
/// of a room as the bits of a fingerprint tell. A mark shows how often each tile was walked on.
pub fn art(hash: Print, key: &[u8]) -> String {
    const WIDE: usize = 17;
    const HIGH: usize = 9;
    const MARKS: &[u8] = b" .o+=*BOX@%&#/^";
    let plain = key::bare(key);
    let mut tiles = [[0usize; WIDE]; HIGH];
    let start = (WIDE / 2, HIGH / 2);
    let (mut x, mut y) = start;
    for byte in hash.digest(&plain) {
        for pair in [0, 2, 4, 6].map(|at| byte >> at & 3) {
            x = if pair & 1 != 0 {
                x + 1
            } else {
                x.saturating_sub(1)
            }
            .min(WIDE - 1);
            y = if pair & 2 != 0 {
                y + 1
            } else {
                y.saturating_sub(1)
            }
            .min(HIGH - 1);
            tiles[y][x] += 1;
        }
    }
    let edge = |name: &str| {
        let left = (WIDE - name.len()) / 2;
        let right = WIDE - name.len() - left;
        format!("+{}{name}{}+\n", "-".repeat(left), "-".repeat(right))
    };
    let mut name = format!("[{} {}]", title(key), key::bits(&plain));
    if name.len() > WIDE {
        name = format!("[{}]", title(key));
    }
    let mut out = edge(&name);
    for (at, row) in tiles.iter().enumerate() {
        out.push('|');
        out.extend(row.iter().enumerate().map(|(column, count)| {
            if (column, at) == (x, y) {
                'E'
            } else if (column, at) == start {
                'S'
            } else {
                char::from(MARKS[(*count).min(MARKS.len() - 1)])
            }
        }));
        out += "|\n";
    }
    out + &edge(&format!("[{}]", hash.0))
}

pub fn babble(options: &Options) -> Result<()> {
    for Found { key, note } in all(options)? {
        let plain = key::bare(&key);
        let words = words(&bu_cipher::hash(160, &plain));
        let (bits, title) = (key::bits(&plain), title(&key));
        print(&format!("{bits} {words} {note} ({title})\n"))?;
    }
    Ok(())
}
/// The Bubble Babble encoding (Huima, 2000), which can be said aloud, and has a checksum in it.
pub fn words(bytes: &[u8]) -> String {
    const VOWELS: &[u8; 6] = b"aeiouy";
    const OTHERS: &[u8; 17] = b"bcdfghklmnprstvzx";
    let three = |byte: usize, sum: usize| {
        [
            VOWELS[((byte >> 6) + sum) % 6],
            OTHERS[byte >> 2 & 15],
            VOWELS[((byte & 3) + sum / 6) % 6],
        ]
    };
    let mut out = vec![b'x'];
    let mut sum = 1;
    let (pairs, last) = bytes.as_chunks::<2>();
    for pair in pairs {
        let [one, two] = pair.map(usize::from);
        out.extend(three(one, sum));
        out.extend([OTHERS[two >> 4], b'-', OTHERS[two & 15]]);
        sum = (sum * 5 + one * 7 + two) % 36;
    }
    out.extend(match last {
        [one] => three((*one).into(), sum),
        _ => [VOWELS[sum % 6], OTHERS[16], VOWELS[sum / 6]],
    });
    out.push(b'x');
    out.into_iter().map(char::from).collect()
}

/// The records of DNS (RFC 4255) that let others check the keys of a host.
pub fn records(options: &Options, host: &str) -> Result<()> {
    let mut hashes = vec![1, 2];
    for option in &options.record {
        let text = shown(option);
        let Some(name) = option.strip_prefix(b"hashalg=") else {
            return Err(fatal(&format!("Invalid option \"{text}\"")));
        };
        hashes = match &name.to_ascii_lowercase()[..] {
            b"sha1" => vec![1],
            b"sha256" => vec![2],
            _ => {
                return Err(fatal(&format!(
                    "Unsupported hash algorithm \"{}\"",
                    shown(name)
                )))
            }
        };
    }
    let files: Vec<PathBuf> = match &options.file {
        Some(file) => vec![file.clone()],
        None => ["rsa", "ecdsa", "ed25519"]
            .map(|name| format!("/etc/ssh/ssh_host_{name}_key.pub").into())
            .into_iter()
            .filter(|file: &PathBuf| file.exists())
            .collect(),
    };
    if files.is_empty() {
        return Err(fatal("no keys found."));
    }
    for file in files {
        if let Err(error) = file.metadata() {
            return Err(fatal(&format!("{}: {}", file.display(), why(&error))));
        }
        let Some(key) = public(&file)? else {
            return Err(fatal(&format!(
                "{} is not a public key file.",
                file.display()
            )));
        };
        let key = key::bare(&key);
        // The numbers of RFC 4255, RFC 6594, and RFC 7479.
        let kind = match bu_ssh::kind(&key) {
            Some(Kind::Rsa) => 1,
            Some(Kind::Ed25519) => 4,
            Some(_) => 3,
            None => return Err(fatal("the key is of a kind that DNS has no number for")),
        };
        for hash in &hashes {
            let sum = bu_cipher::hash(if *hash == 1 { 160 } else { 256 }, &key);
            let hex: String = sum.iter().map(|byte| format!("{byte:02x}")).collect();
            print(&match options.generic {
                // Any type of record can stand like this (RFC 3597).
                true => format!(
                    "{host} IN TYPE44 \\# {} {kind:02x} {hash:02x} {hex}\n",
                    sum.len() + 2
                ),
                false => format!("{host} IN SSHFP {kind} {hash} {hex}\n"),
            })?;
        }
    }
    Ok(())
}
