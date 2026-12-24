use super::*;
use std::{
    io::{BufWriter, IsTerminal, Read, Write},
    os::fd::AsFd,
};

/// The shortest password that a user who is not root may choose.
pub(super) const LEAST: usize = 8;
/// What passwd says after the reason, when it changes nothing.
fn unchanged() -> Failure {
    let text = "Authentication token manipulation error\npasswd: password unchanged";
    Kind::Status(10).with(text)
}

/// Why passwd -u refuses a lock without a password behind it.
const PASSWORDLESS: &str = "unlocking the password would result in a passwordless account.\n\
     You should set a password with usermod -p to unlock the password of this account.";

pub(super) fn unsupported(method: &[u8]) -> Failure {
    Kind::Option.with(format!("unsupported crypt method: {}", shown(method)))
}

pub(super) fn prompt(message: &str) -> Result<Secret> {
    let tty = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .map_err(ioerr)?;
    Ok(session::read_password(tty.as_fd(), message)?)
}

/// Like `prompt`, but without a terminal on standard input the answer is the
/// next line there. Reading by bytes leaves the lines behind it.
fn answer(message: &str) -> Result<Secret> {
    let stdin = io::stdin();
    if stdin.is_terminal() {
        return prompt(message);
    }
    let _ = io::stderr().write_all(message.as_bytes());
    // A growing buffer would leave copies of the password.
    let mut secret = Secret(Vec::with_capacity(session::MAX_PASSWORD));
    let mut file = fs::File::from(stdin.as_fd().try_clone_to_owned().map_err(ioerr)?);
    loop {
        let mut byte = [0];
        match file.read(&mut byte) {
            Ok(0) if secret.0.is_empty() => return Err(Kind::Ended.with("password input ended")),
            Ok(0) => return Ok(secret),
            Ok(_) if byte[0] == b'\n' => return Ok(secret),
            Ok(_) if byte[0] == 0 || secret.0.len() == session::MAX_PASSWORD => {
                return Err("password input invalid".into())
            }
            Ok(_) => secret.0.push(byte[0]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(ioerr(e).into()),
        }
    }
}

pub(super) fn verify(stored: &[u8], input: &Secret) -> Result<()> {
    let reject = "authentication failed";
    let setting = std::str::from_utf8(stored)
        .ok()
        .and_then(|s| s.rsplit_once('$'))
        .ok_or(reject)?
        .0;
    let computed = bu_crypt::crypt(&input.0, setting).map_err(|_| reject)?;
    if computed.len() != stored.len()
        || computed
            .bytes()
            .zip(stored)
            .fold(0, |d, (a, b)| d | (a ^ b))
            != 0
    {
        return Err(reject.into());
    }
    Ok(())
}
pub(super) fn hash(pw: &[u8], rounds: u32) -> Result<Vec<u8>> {
    if !(1..=session::MAX_PASSWORD).contains(&pw.len()) {
        return Err("password must contain 1 to 1024 bytes".into());
    }
    Ok(bu_crypt::crypt(pw, &format!("$6$rounds={rounds}${}", bu_crypt::salt()?))?.into_bytes())
}
/// The hash of a password that a user chooses.
pub(super) fn chosen(pw: &Secret) -> Result<Vec<u8>> {
    if pw.0.len() < LEAST {
        return Err(format!("password must contain {LEAST} to 1024 bytes").into());
    }
    hash(&pw.0, bu_crypt::DEFAULT_ROUNDS)
}
/// Ask for a new password of at least `least` bytes twice, up to three times.
pub(super) fn new_password(least: usize) -> Result<Vec<u8>> {
    new_password_from(least, &mut answer)
}
pub(super) fn new_password_from(
    least: usize,
    ask: &mut dyn FnMut(&str) -> Result<Secret>,
) -> Result<Vec<u8>> {
    let refuse = |why: &str| {
        eprintln!("{why}");
        unchanged()
    };
    for _ in 0..3 {
        let mut next = |message| {
            ask(message).map_err(|why| match why.kind {
                Kind::Ended => refuse("Password change has been aborted."),
                _ => refuse(&why.to_string()),
            })
        };
        let first = next("New password: ")?;
        let second = next("Retype new password: ")?;
        if first.0 != second.0 {
            return Err(refuse("Sorry, passwords do not match."));
        }
        if first.0.is_empty() {
            eprintln!("No password has been supplied.");
        } else if first.0.len() < least {
            eprintln!("You must choose a longer password.");
        } else {
            return hash(&first.0, bu_crypt::DEFAULT_ROUNDS);
        }
    }
    Err(unchanged())
}
fn report(out: &mut impl Write, row: &Row) -> Result<()> {
    let state = match row[1].first() {
        None => "NP",
        Some(b'!' | b'*') => "L",
        _ => "P",
    };
    let date = if row[2].is_empty() {
        "-1".into()
    } else {
        bu_time::Zone::utc()
            .format(
                bu_time::Timestamp::new(i64::from(number(&row[2])?) * 86400, 0)
                    .map_err(|_| Kind::Value.with("invalid date"))?,
                "%F",
            )
            .map_err(|_| Kind::Value.with("invalid date"))?
    };
    let age = |n: usize| parse::id(&row[n]).map(i64::from).unwrap_or(-1);
    writeln!(
        out,
        "{} {state} {date} {} {} {} {}",
        std::str::from_utf8(&row[0]).map_err(|_| "invalid login")?,
        age(3),
        age(4),
        age(5),
        age(6)
    )
    .map_err(ioerr)
    .map_err(Failure::from)
}
/// Whether an option changes a field of the entry.
pub(super) fn updates(a: &Args) -> bool {
    [
        "delete", "lock", "unlock", "expire", "mindays", "maxdays", "inactive", "warndays",
    ]
    .iter()
    .any(|k| a.has(k))
}
/// Whether passwd asks for a new password.
pub(super) fn asks(a: &Args) -> bool {
    !a.has("status") && !updates(a)
}
pub(super) fn all(db: &Db, a: &Args, uid: u32) -> Result<()> {
    if uid != 0 || !a.has("status") || updates(a) || !a.0.operands.is_empty() {
        return Err(Kind::Combination.with("incompatible options"));
    }
    let mut out = BufWriter::new(std::io::stdout().lock());
    for user in &db.users {
        report(&mut out, &db.passwords[lookup(&db.passwords, &user[0])?])?;
    }
    out.flush().map_err(ioerr).map_err(Failure::from)
}

pub(super) fn change(db: &mut Db, a: &Args, uid: u32, user: &[u8]) -> Result<()> {
    let n = user_row(&db.passwords, user)?;
    let row = &mut db.passwords[n];
    if a.has("status") {
        if updates(a) {
            return Err(Kind::Combination.with("incompatible options"));
        }
        return report(&mut std::io::stdout(), row);
    }
    if !updates(a) {
        if uid != 0 {
            println!("Changing password for {}.", shown(user));
            let current = answer("Current password: ").map_err(|_| unchanged())?;
            verify(&row[1], &current).map_err(|_| unchanged())?;
            let today = ac::today();
            if parse::id(&row[7]).is_some_and(|day| day < today)
                || parse::id(&row[2])
                    .zip(parse::id(&row[3]))
                    .is_some_and(|(last, min)| last != 0 && today < last.saturating_add(min))
            {
                return Err("password change not permitted".into());
            }
        }
        row[1] = new_password(if uid == 0 { 1 } else { LEAST })?;
        row[2] = change_day().to_string().into_bytes();
        return Ok(());
    }
    if uid != 0 {
        return Err("root required".into());
    }
    if ["lock", "unlock", "delete"]
        .iter()
        .filter(|k| a.has(k))
        .count()
        > 1
    {
        return Err(Kind::Combination.with("incompatible options"));
    }
    if a.has("lock") && !row[1].starts_with(b"!") {
        row[1].insert(0, b'!')
    }
    if a.has("unlock") && row[1].starts_with(b"!") {
        if row[1].len() == 1 {
            return Err(Kind::Status(3).with(PASSWORDLESS));
        }
        row[1].remove(0);
    }
    // The reference records the change day for -l and -u, even when the
    // password was already locked.
    if a.has("lock") || a.has("unlock") {
        row[2] = change_day().to_string().into_bytes()
    }
    if a.has("delete") {
        row[1].clear();
        row[2] = change_day().to_string().into_bytes()
    }
    if a.has("expire") {
        row[2] = b"0".to_vec()
    }
    for (i, key) in [
        (3, "mindays"),
        (4, "maxdays"),
        (5, "warndays"),
        (6, "inactive"),
    ] {
        if let Some(v) = a.get(key) {
            row[i] = if v == b"-1" {
                vec![]
            } else {
                edit::typed("numeric argument", v)?.to_string().into_bytes()
            }
        }
    }
    Ok(())
}

/// How chpasswd and chgpasswd write a password: hashed by one method, or as it is.
pub(super) fn one_form(a: &Args) -> Result<()> {
    if ["crypt-method", "encrypted", "md5"].iter().filter(|k| a.has(k)).count() > 1 {
        return Err(Kind::Combination.with("the -c, -e, and -m flags are exclusive"));
    }
    if a.has("sha-rounds") && !a.has("crypt-method") {
        return Err(Kind::Combination.with("-s flag is only allowed with the -c flag"));
    }
    Ok(())
}

pub(super) fn batch(db: &mut Db, a: &Args) -> Result<()> {
    batch_from(db, a, io::stdin().lock())
}
pub(super) fn batch_from(db: &mut Db, a: &Args, mut stdin: impl Read) -> Result<()> {
    if !a.0.operands.is_empty() {
        return Err(Kind::Combination.with("unexpected operand"));
    }
    one_form(a)?;
    let method = a.get("crypt-method").unwrap_or(b"SHA512");
    // The original has SHA256, so a wrong line comes first there.
    let known = method == b"SHA256";
    if method != b"SHA512" && !known {
        return Err(unsupported(method));
    }
    let rounds = a
        .get("sha-rounds")
        .map(number)
        .transpose()?
        .unwrap_or(bu_crypt::DEFAULT_ROUNDS);
    const LIMIT: usize = 1 << 20;
    let mut input = Secret(vec![0; LIMIT + 1]);
    let mut used = 0;
    loop {
        let n = stdin.read(&mut input.0[used..]).map_err(ioerr)?;
        if n == 0 {
            break;
        }
        used += n;
        if used > LIMIT {
            return Err("batch exceeds 1 MiB".into());
        }
    }
    for (line_no, line) in (1..).zip(input.0[..used].split_inclusive(|b| *b == b'\n')) {
        let line = line.strip_suffix(b"\n").unwrap_or(line);
        let i = line.iter().position(|b| *b == b':').ok_or_else(|| {
            format!(
                "line {line_no}: missing new password\nchpasswd: error detected, changes ignored"
            )
        })?;
        let user = &line[..i];
        let refuse = |e: Failure| {
            format!("line {line_no}: {e}\nchpasswd: error detected, changes ignored")
        };
        user_row(&db.users, user).map_err(refuse)?;
        let n = user_row(&db.passwords, user).map_err(refuse)?;
        let value = &line[i + 1..];
        if known {
            continue;
        }
        db.passwords[n][1] = if a.has("encrypted") {
            if value.is_empty() || value.contains(&b':') {
                return Err("invalid password field".into());
            }
            value.to_vec()
        } else {
            hash(value, rounds)?
        };
        db.passwords[n][2] = change_day().to_string().into_bytes();
    }
    if known { Err(unsupported(method)) } else { Ok(()) }
}
