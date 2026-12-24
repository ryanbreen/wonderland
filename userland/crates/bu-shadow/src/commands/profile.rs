use super::*;
use std::{
    io::{BufRead, Read},
    os::unix::fs::PermissionsExt,
};

fn shells(root: &Path) -> Result<Vec<Vec<u8>>> {
    let bytes = read(root, "shells", 0o644)?.ok_or("missing shells")?;
    Ok(bytes
        .split(|b| *b == b'\n')
        .map(|l| {
            l.split(|b| *b == b'#')
                .next()
                .unwrap_or_default()
                .trim_ascii()
        })
        .filter(|s| parse::absolute(s))
        .map(<[u8]>::to_vec)
        .collect())
}
pub(super) fn list(root: &Path, a: &Args) -> Result<()> {
    if !a.0.operands.is_empty() || a.has("shell") {
        return Err(Kind::Combination.with("incompatible options"));
    }
    let mut out = io::stdout().lock();
    for s in shells(root)? {
        out.write_all(&s)
            .and_then(|_| out.write_all(b"\n"))
            .map_err(ioerr)?;
    }
    Ok(())
}

fn ask(label: &str) -> Result<Vec<u8>> {
    eprint!("{label}: ");
    let mut line = Vec::new();
    io::stdin()
        .lock()
        .take(1026)
        .read_until(b'\n', &mut line)
        .map_err(ioerr)?;
    if line.pop() != Some(b'\n') || line.len() > 1024 {
        return Err("missing or oversized input".into());
    }
    Ok(line)
}
fn allowed(root: &Path, uid: u32) -> Result<Vec<u8>> {
    if uid == 0 {
        return Ok(b"frwh".to_vec());
    }
    let defs = read(root, "login.defs", 0o644)?.unwrap_or_default();
    for line in defs.split(|b| *b == b'\n') {
        let mut parts = line
            .split(u8::is_ascii_whitespace)
            .filter(|s| !s.is_empty());
        if parts.next() == Some(b"CHFN_RESTRICT") {
            return Ok(match parts.next().unwrap_or_default() {
                b"yes" => b"rwh".to_vec(),
                b"no" => b"frwh".to_vec(),
                fields => fields.to_vec(),
            });
        }
    }
    Ok(Vec::new())
}

#[test]
fn absent_restriction_leaves_profile_read_only() {
    let root = Path::new("missing-profile-prefix");
    assert!(allowed(root, 1000).unwrap().is_empty());
    assert_eq!(allowed(root, 0).unwrap(), b"frwh");
}

/// Refuse a field that the record cannot hold, or that a phone number is not,
/// and warn of bytes that are not ASCII, in the original's words.
fn check_fields(profile: &[Vec<u8>]) -> Result<()> {
    for (i, field) in profile.iter().enumerate() {
        let name = shown(field);
        let bad = |b: &u8| b.is_ascii_control() || *b == b':' || i < 4 && b",=".contains(b);
        let wide = !field.is_ascii();
        if field.iter().any(bad) || wide && (i == 2 || i == 3) {
            return Err(match i {
                0 => format!("invalid name: '{name}'"),
                1 => format!("invalid room number: '{name}'"),
                2 => format!("invalid work phone: '{name}'"),
                3 => format!("invalid home phone: '{name}'"),
                _ => format!("'{name}' contains illegal characters"),
            }
            .into());
        }
        if wide {
            match i {
                0 => eprintln!("chfn: name with non-ASCII characters: '{name}'"),
                1 => eprintln!("chfn: room number with non-ASCII characters: '{name}'"),
                _ => eprintln!("chfn: '{name}' contains non-ASCII characters"),
            }
        }
    }
    Ok(())
}

pub(super) fn change(
    root: &Path,
    db: &mut Db,
    tool: &str,
    a: &Args,
    uid: u32,
    user: &[u8],
) -> Result<()> {
    if uid != 0 {
        let shadow = &db.passwords[lookup(&db.passwords, user)?];
        passwords::verify(&shadow[1], &passwords::prompt("Password: ")?)?;
    }
    let i = lookup(&db.users, user)?;
    let row = &mut db.users[i];
    if tool == "chsh" {
        let shell = match a.get("shell") {
            Some(s) => s.to_vec(),
            None => ask("Login shell")?,
        };
        if !parse::absolute(&shell) {
            return Err("expected an absolute shell path".into());
        }
        let list = shells(root)?;
        if uid != 0 && (!list.contains(&row[6]) || !list.contains(&shell)) {
            return Err("restricted shell".into());
        }
        let warn = |why: &str| eprintln!("chsh: Warning: {} {why}", shown(&shell));
        if !list.contains(&shell) {
            warn("is an invalid shell");
        }
        match fs::metadata(root.join(path(&shell[1..]))) {
            Ok(m) if m.is_file() && m.permissions().mode() & 0o111 != 0 => {}
            Ok(_) if uid != 0 => return Err("shell is not executable".into()),
            Err(e) if uid != 0 => return Err(ioerr(e).into()),
            Ok(_) => warn("is not executable"),
            Err(_) => warn("does not exist"),
        }
        row[6] = shell;
        return Ok(());
    }
    let fields = [
        a.get("full-name"),
        a.get("office").or(a.get("room")),
        a.get("office-phone").or(a.get("work-phone")),
        a.get("home-phone"),
    ];
    let other = a.get("other");
    let interactive = other.is_none() && fields.iter().all(Option::is_none);
    let valid = allowed(root, uid)?;
    if valid.is_empty() || uid != 0 && other.is_some() {
        return Err("field change restricted".into());
    }
    let mut profile: Vec<_> = row[4]
        .splitn(5, |b| *b == b',')
        .map(<[u8]>::to_vec)
        .collect();
    while profile.len() < 4 {
        profile.push(vec![])
    }
    for (i, value) in fields.into_iter().enumerate() {
        if !valid.contains(&b"frwh"[i]) {
            if value.is_some() {
                return Err("field change restricted".into());
            }
            continue;
        }
        let data = if interactive {
            let v = ask(["Full name", "Office", "Work phone", "Home phone"][i])?;
            if v.is_empty() {
                continue;
            }
            if v == b"none" {
                vec![]
            } else {
                v
            }
        } else if let Some(v) = value {
            v.to_vec()
        } else {
            continue;
        };
        profile[i] = data
    }
    if let Some(other) = other {
        profile.truncate(4);
        profile.push(other.to_vec());
    }
    check_fields(&profile)?;
    row[4] = profile.join(&b',');
    // getpwent packs these five strings, each with a trailing NUL.
    let packed: usize = [0, 1, 4, 5, 6].iter().map(|&i| row[i].len() + 1).sum();
    if packed > 1024 {
        return Err("profile exceeds the account reader buffer".into());
    }
    Ok(())
}
