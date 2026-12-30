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
    let mut out = bu_sys::stdout();
    for s in shells(root)? {
        out.write_all(&s)
            .and_then(|_| out.write_all(b"\n"))
            .map_err(ioerr)?;
    }
    Ok(())
}

fn say(text: &[u8]) -> Result<()> {
    let mut out = bu_sys::stdout();
    Ok(out
        .write_all(text)
        .and_then(|_| out.flush())
        .map_err(ioerr)?)
}

fn greet(what: &str, user: &[u8]) -> Result<()> {
    say(format!(
        "Changing the {what} for {}\nEnter the new value, or press ENTER for the default\n",
        shown(user)
    )
    .as_bytes())
}

/// Ask for a value. An empty line, and the end of the input, keep the old one,
/// and a line of blanks clears it.
pub(in crate) fn ask(label: &str, old: &[u8]) -> Result<Vec<u8>> {
    say(&[b"\t", label.as_bytes(), b" [", old, b"]: "].concat())?;
    let line = answer()?;
    Ok(match line.strip_suffix(b"\n") {
        None | Some([]) => old.to_vec(),
        Some(line) => line.trim_ascii().to_vec(),
    })
}
/// The next line, with its end unless the input ends there.
fn answer() -> Result<Vec<u8>> {
    let mut line = Vec::new();
    editor::interruptible(|| {
        let mut input = io::stdin().lock().take(1026);
        input.read_until(b'\n', &mut line).map_err(ioerr)?;
        Ok(())
    })?;
    if line.len() > 1025 {
        return Err("oversized input".into());
    }
    Ok(line)
}
/// The public profile of a new account, asked until the caller agrees with it, as
/// adduser(8) does through chfn(1). The end of the input agrees too.
pub(super) fn agreed(user: &[u8]) -> Result<Vec<u8>> {
    let mut agreed = Vec::new();
    loop {
        let profile = every_field(user, &agreed)?;
        if let Err(why) = check_fields(&profile) {
            bu_sys::eprintln!("adduser: {why}");
            continue;
        }
        agreed = joined(profile);
        loop {
            say(b"Is the information correct? [Y/n] ")?;
            match answer()?.trim_ascii() {
                b"" | b"y" | b"Y" => return Ok(agreed),
                b"n" | b"N" => break,
                _ => {}
            }
        }
    }
}
/// Ask for all five parts of a profile.
fn every_field(user: &[u8], old: &[u8]) -> Result<Vec<Vec<u8>>> {
    greet("user information", user)?;
    let labels = LABELS.into_iter().chain(["Other"]);
    parts(old).iter().zip(labels).map(|(old, label)| ask(label, old)).collect()
}
fn parts(profile: &[u8]) -> Vec<Vec<u8>> {
    let mut parts: Vec<_> = profile.splitn(5, |b| *b == b',').map(<[u8]>::to_vec).collect();
    parts.resize(5, vec![]);
    parts
}
fn joined(mut profile: Vec<Vec<u8>>) -> Vec<u8> {
    if profile[4].is_empty() {
        profile.pop();
    }
    profile.join(&b',')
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
                0 => bu_sys::eprintln!("chfn: name with non-ASCII characters: '{name}'"),
                1 => bu_sys::eprintln!("chfn: room number with non-ASCII characters: '{name}'"),
                _ => bu_sys::eprintln!("chfn: '{name}' contains non-ASCII characters"),
            }
        }
    }
    Ok(())
}

const LABELS: [&str; 4] = ["Full Name", "Room Number", "Work Phone", "Home Phone"];

pub(super) fn change(
    root: &Path,
    db: &mut Db,
    tool: &str,
    a: &Args,
    uid: u32,
    user: &[u8],
    may_use: impl FnOnce() -> Result<Option<std::result::Result<(), String>>>,
) -> Result<()> {
    let i = lookup(&db.users, user)?;
    let hash = db.hash(&db.users[i]).to_vec();
    // What the caller may not change is refused before the password.
    let known = || match (may_use()?, uid) {
        (Some(answer), _) => answer.map_err(|why| Failure::from(format!("PAM: {why}"))),
        (None, 0) => Ok(()),
        _ => passwords::verify(&hash, &passwords::answer("Password: ")?),
    };
    let row = &mut db.users[i];
    if tool == "chsh" {
        if uid != 0 && !shells(root)?.contains(&row[6]) {
            let text = format!("You may not change the shell for '{}'.", shown(user));
            return Err(Failure::whole(1, text));
        }
        known()?;
        let shell = match a.get("shell") {
            Some(s) => s.to_vec(),
            None => {
                greet("login shell", user)?;
                ask("Login Shell", &row[6])?
            }
        };
        if shell.iter().any(|b| *b == b':' || b.is_ascii_control()) {
            return Err(format!("Invalid entry: {}", shown(&shell)).into());
        }
        // A record without a shell means /bin/sh.
        if uid == 0 && shell.is_empty() {
            row[6] = shell;
            return Ok(());
        }
        if !parse::absolute(&shell) {
            return Err("expected an absolute shell path".into());
        }
        let list = shells(root)?;
        if uid != 0 && !list.contains(&shell) {
            return Err(format!("{} is an invalid shell", shown(&shell)).into());
        }
        let warn = |why: &str| bu_sys::eprintln!("chsh: Warning: {} {why}", shown(&shell));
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
    let barred = |i: usize| fields[i].is_some() && !valid.contains(&b"frwh"[i]);
    if valid.is_empty() || uid != 0 && other.is_some() || (0..4).any(barred) {
        return Err(denied(tool));
    }
    known()?;
    let mut profile = parts(&row[4]);
    if interactive && uid == 0 {
        profile = every_field(user, &row[4])?;
    } else if interactive {
        greet("user information", user)?;
    }
    // What root was asked for is there.
    for (i, value) in fields.into_iter().enumerate().filter(|_| !interactive || uid != 0) {
        if !valid.contains(&b"frwh"[i]) {
            if interactive {
                say(&[b"\t", LABELS[i].as_bytes(), b": ", &profile[i], b"\n"].concat())?;
            }
        } else if interactive {
            profile[i] = ask(LABELS[i], &profile[i])?;
        } else if let Some(v) = value {
            profile[i] = v.to_vec();
        }
    }
    if let Some(other) = other {
        profile[4] = other.to_vec();
    }
    check_fields(&profile)?;
    row[4] = joined(profile);
    // getpwent packs these five strings, each with a trailing NUL.
    let packed: usize = [0, 1, 4, 5, 6].iter().map(|&i| row[i].len() + 1).sum();
    if packed > 1024 {
        return Err("profile exceeds the account reader buffer".into());
    }
    Ok(())
}
