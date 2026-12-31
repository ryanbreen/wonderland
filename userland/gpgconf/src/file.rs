//! A file with options, of which this program changes a part of its own and leaves the rest alone.
use crate::parts::{Kind, Part, Row, LIST};
use bu_pgp::options::{file, flag, value, Known};
use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

/// What is on both sides of the part of this program, as in the files of GnuPG.
const MARK: &str = "###+++--- GPGConf ---+++###";
/// How the lines behind it begin, from this program and from that of GnuPG.
const REMARKS: [&[u8]; 5] = [
    b"# gpgconf wrote the lines between",
    b"# lines above, and leaves those",
    b"# GPGConf edited this",
    b"# It will disable options",
    b"# never change anything",
];
/// The most times that an option without a value can be there.
const MOST: u32 = 99;

/// What an option will be.
#[derive(Debug)]
pub struct Change {
    pub row: &'static Row,
    /// Its values, or none to take it away. One without a value has an empty one for each time.
    pub values: Vec<Vec<u8>>,
}

/// Bytes between colons, or between the commas of a list.
pub fn escaped(raw: &[u8], in_list: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    for b in raw {
        match b {
            b'%' | b':' | 0..=31 => out.extend(format!("%{b:02x}").bytes()),
            b',' if in_list => out.extend(b"%2c"),
            b => out.push(*b),
        }
    }
    out
}
fn plain(raw: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut rest = raw;
    while let Some((first, after)) = rest.split_first() {
        rest = after;
        out.push(match first {
            b'%' => {
                let own = bu_pgp::say::unhex(after.get(..2)?)?;
                rest = &after[2..];
                own[0]
            }
            own => *own,
        });
    }
    Some(out)
}

/// The values that a file gives, as `--list-options` shows them.
pub fn shown(row: &Row, text: &[u8]) -> Vec<u8> {
    let known: Vec<Known> = vec![match row.kind {
        Kind::Nothing => flag(row.name),
        _ => value(row.name),
    }];
    let mut found: Vec<Vec<u8>> = Vec::new();
    // Each line alone, as the others have options that are not known here.
    for line in text.split(|b| *b == b'\n') {
        let own = file(&known, line).unwrap_or_default();
        found.extend(own.into_iter().map(|own| own.value.as_bytes().to_vec()));
    }
    let is_list = row.flags & LIST != 0;
    if row.kind == Kind::Nothing {
        let count = if is_list {
            found.len()
        } else {
            found.len().min(1)
        };
        return match count {
            0 => Vec::new(),
            count => count.to_string().into(),
        };
    }
    if !is_list {
        found.drain(..found.len().saturating_sub(1));
    }
    let one = |own: Vec<u8>| match row.kind {
        Kind::Signed | Kind::Number => {
            let own = OsStr::from_bytes(&own);
            bu_pgp::options::number(own).to_string().into()
        }
        _ => [b"\"", &escaped(&own, is_list)[..]].concat(),
    };
    found.into_iter().map(one).collect::<Vec<_>>().join(&b',')
}

/// The changes that lines tell, each with a name, flags, and a value.
pub fn changes(part: &Part, text: &[u8]) -> Result<Vec<Change>, String> {
    let mut all: Vec<Change> = Vec::new();
    for line in text.split(|b| *b == b'\n').filter(|own| !own.is_empty()) {
        let mut parts = line.split(|b| *b == b':');
        let name = String::from_utf8_lossy(parts.next().unwrap_or_default());
        let row = part.row(&name).ok_or_else(|| {
            let name = bu_pgp::say::shown(name.as_bytes());
            format!("unknown option {name}")
        })?;
        let flags = parts.next().unwrap_or_default();
        let flags: u32 = match flags {
            b"" => 0,
            own => std::str::from_utf8(own)
                .ok()
                .and_then(|own| own.parse().ok())
                .ok_or_else(|| format!("option {name} has flags that are no number"))?,
        };
        if all.iter().any(|own| own.row.name == row.name) {
            return Err(format!("option {name} is there twice"));
        }
        let raw = parts.next().unwrap_or_default();
        let values = match flags & 16 != 0 {
            true => Vec::new(),
            false => values(row, raw)?,
        };
        all.push(Change { row, values });
    }
    Ok(all)
}
fn values(row: &Row, raw: &[u8]) -> Result<Vec<Vec<u8>>, String> {
    let name = row.name;
    if row.kind == Kind::Nothing {
        let own = std::str::from_utf8(raw)
            .ok()
            .and_then(|own| own.parse().ok());
        let own = own.filter(|own| (1..=MOST).contains(own));
        let own = own.ok_or_else(|| {
            format!("option {name} has no value, only how often it is there: 1 to {MOST}")
        })?;
        return Ok(vec![Vec::new(); own as usize]);
    }
    if raw.is_empty() {
        return Err(format!("option {name} needs a value"));
    }
    let all: Vec<&[u8]> = match row.flags & LIST != 0 {
        true => raw.split(|b| *b == b',').collect(),
        false => vec![raw],
    };
    let one = |raw: &[u8]| match row.kind {
        Kind::Signed | Kind::Number => {
            let digits = match row.kind {
                Kind::Signed => raw.strip_prefix(b"-").unwrap_or(raw),
                _ => raw,
            };
            let is_one = std::str::from_utf8(digits).is_ok_and(|own| {
                own.bytes().all(|b| b.is_ascii_digit()) && own.parse::<u32>().is_ok()
            });
            is_one
                .then(|| raw.to_vec())
                .ok_or_else(|| format!("option {name} needs a number"))
        }
        _ => {
            let own = raw.strip_prefix(b"\"");
            let own = own.ok_or_else(|| format!("the value of {name} must begin with a \""))?;
            let own = plain(own);
            let own =
                own.ok_or_else(|| format!("the value of {name} has a % without two digits"))?;
            // A line of the file must not become two, or none.
            if own.trim_ascii().is_empty() || own.iter().any(u8::is_ascii_control) {
                return Err(format!("the value of {name} cannot be in a file"));
            }
            Ok(own)
        }
    };
    all.into_iter().map(one).collect()
}

/// The text of a file after changes at some time.
pub fn changed(old: &[u8], part: &Part, changes: &[Change], time: &str) -> Vec<u8> {
    let named = |line: &[u8]| {
        let line = line.trim_ascii_start();
        let end = line.iter().position(u8::is_ascii_whitespace);
        let name = &line[..end.unwrap_or(line.len())];
        changes.iter().any(|own| own.row.name.as_bytes() == name)
    };
    let mut before = Vec::new();
    let mut within: Vec<&[u8]> = Vec::new();
    let mut after: Vec<&[u8]> = Vec::new();
    let mut marks = 0;
    let old = old.strip_suffix(b"\n").unwrap_or(old);
    let lines = old.split(|b| *b == b'\n').filter(|_| !old.is_empty());
    for line in lines {
        let is_mark = line.starts_with(MARK.as_bytes()) && marks < 2;
        marks += usize::from(is_mark);
        match marks {
            _ if is_mark => {}
            0 if named(line) => {
                before.extend(format!("# gpgconf took this out on {time}:\n# ").bytes());
                before.extend(line);
                before.push(b'\n');
            }
            0 => {
                before.extend(line);
                before.push(b'\n');
            }
            1 if named(line) => {}
            1 => within.push(line),
            // The remark of whoever changed the file last.
            _ if after.is_empty() && REMARKS.iter().any(|own| line.starts_with(own)) => {}
            _ => after.push(line),
        }
    }
    let mut out = before;
    if marks == 0 {
        out.push(b'\n');
    }
    let mut add = |line: &[u8]| {
        out.extend(line);
        out.push(b'\n');
    };
    add(MARK.as_bytes());
    within.into_iter().for_each(&mut add);
    for row in part.rows {
        let own = changes.iter().find(|own| own.row.name == row.name);
        for value in own.iter().flat_map(|own| &own.values) {
            match value.is_empty() {
                true => add(row.name.as_bytes()),
                false => add(&[row.name.as_bytes(), b" ", value].concat()),
            }
        }
    }
    add(format!("{MARK} {time}").as_bytes());
    add(b"# gpgconf wrote the lines between the marks. It takes out what they set from the");
    add(b"# lines above, and leaves those below as they are.");
    after.into_iter().for_each(&mut add);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parts::PARTS;

    fn agent() -> &'static Part {
        PARTS.iter().find(|own| own.name == "gpg-agent").unwrap()
    }
    #[test]
    fn a_file_keeps_what_is_not_changed() {
        let old = b"# mine\nmax-cache-ttl 5\n  quiet  \n#verbose\nlog-file /x";
        let first = changes(agent(), b"max-cache-ttl:0:7\nquiet:16:\nverbose:0:2\n").unwrap();
        let text = changed(old, agent(), &first, "T");
        let own = String::from_utf8(text.clone()).unwrap();
        let start = "# mine\n# gpgconf took this out on T:\n# max-cache-ttl 5\n\
            # gpgconf took this out on T:\n#   quiet  \n#verbose\nlog-file /x\n\n";
        assert!(own.starts_with(&format!(
            "{start}{MARK}\nverbose\nverbose\nmax-cache-ttl 7\n{MARK} T\n# "
        )));
        // What a person wrote below stays, and is the last word.
        let text = [&text[..], b"max-cache-ttl 9\n# end\n"].concat();
        let second = changes(agent(), b"max-cache-ttl:0:8\nlog-file:0:\"/a%25 b\n").unwrap();
        let own = String::from_utf8(changed(&text, agent(), &second, "U")).unwrap();
        let end = own.split_once(&format!("{MARK}\n")).unwrap().1;
        assert!(end.starts_with(&format!(
            "verbose\nverbose\nlog-file /a% b\nmax-cache-ttl 8\n{MARK} U\n"
        )));
        assert!(end.ends_with("are.\nmax-cache-ttl 9\n# end\n"));
        let row = |name| agent().row(name).unwrap();
        assert_eq!(shown(row("max-cache-ttl"), own.as_bytes()), b"9");
        assert_eq!(shown(row("verbose"), own.as_bytes()), b"2");
        assert_eq!(shown(row("log-file"), own.as_bytes()), b"\"/a%25 b");
        assert_eq!(shown(row("quiet"), own.as_bytes()), b"");
    }
    #[test]
    fn a_value_stays_in_its_line() {
        for bad in [
            "foo:0:1",
            "verbose:0:0",
            "verbose:0:-1",
            "verbose:0:4294967295",
            "verbose",
            ":0:1",
            "log-file:0:/x",
            "log-file:0:\"",
            "log-file:0:\"a%0Aquiet",
            "log-file:0:\"%zz",
            "max-cache-ttl:0:",
            "max-cache-ttl:0:-5",
            "max-cache-ttl:0:7x",
            "max-cache-ttl:x:1",
            "Monitor:0:1",
            "max-cache-ttl:0:1\nmax-cache-ttl:0:2",
        ] {
            assert!(changes(agent(), bad.as_bytes()).is_err(), "{bad}");
        }
        let gpg = &PARTS[0];
        let own = changes(gpg, b"group:0:\"a=b%2cc,\"d=e\n").unwrap();
        assert_eq!(own[0].values, [&b"a=b,c"[..], b"d=e"]);
        let text = changed(b"", gpg, &own, "T");
        assert_eq!(shown(own[0].row, &text), b"\"a=b%2cc,\"d=e");
    }
    #[test]
    fn a_damaged_change_ends() {
        let whole = b"group:0:\"a=b%2cc,\"d=e\nverbose:0:3\nmarginals-needed:0:3\ncompliance:16:\n";
        bu_damage::run("changes", 20_000, 1 << 20, &[whole.to_vec()], |raw| {
            if let Ok(own) = changes(&PARTS[0], raw) {
                changed(raw, &PARTS[0], &own, "T");
            }
        });
    }
}
