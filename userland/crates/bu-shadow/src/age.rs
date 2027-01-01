use super::*;
use bu_time::{Times, Timestamp, Zone};
use std::{
    io,
    os::unix::{ffi::OsStringExt, process::CommandExt},
};

pub const NO_SHADOW: &str = "the shadow password file is not present";

fn instant(day: u32) -> Result<Timestamp> {
    Timestamp::new(i64::from(day) * 86400, 0).map_err(|_| "date out of range".into())
}
fn format_day(day: u32, iso: bool, times: &Times) -> Result<Vec<u8>> {
    let format: &[u8] = if iso { b"%F" } else { b"%b %d, %Y" };
    Zone::utc()
        .strftime(instant(day)?, format, times)
        .map_err(|_| Kind::Value.with("invalid date"))
}
/// The day of an option: a number of days since 1970, a date in any of the forms of
/// date(1), or words such as `tomorrow`. The days are those of UTC.
pub fn date(value: &[u8]) -> Result<Vec<u8>> {
    if value == b"-1" || value.is_empty() {
        return Ok(Vec::new());
    }
    if value.iter().all(u8::is_ascii_digit) {
        return Ok(number(value)?.to_string().into_bytes());
    }
    let wrong = || Kind::Value.with("invalid date");
    let text = std::str::from_utf8(value).map_err(|_| wrong())?;
    // A number with a sign, or one of seconds, is no day.
    if text.starts_with('@') || !text.contains(|c: char| c.is_ascii_alphabetic() || "-/".contains(c)) {
        return Err(wrong());
    }
    // The letters of the military zones are taken for the slip that they are here.
    let letter = |word: &str| word.len() == 1 && word.as_bytes()[0].is_ascii_alphabetic();
    if text.split_whitespace().any(letter) {
        return Err(wrong());
    }
    if text.trim_start_matches(['-', '+']).bytes().all(|b| b.is_ascii_digit()) {
        return Err(wrong());
    }
    let time = Zone::utc().parse(text, instant(ac::today())?).map_err(|_| wrong())?;
    let days = u32::try_from(time.seconds().div_euclid(86400)).map_err(|_| wrong())?;
    Ok(days.to_string().into_bytes())
}
fn list(row: &Row, iso: bool) -> Result<()> {
    let times = Times::current();
    let field = |i: usize| parse::id(&row[i]);
    let show = |d: Option<u32>| {
        d.map(|n| format_day(n, iso, &times))
            .unwrap_or_else(|| Ok(b"never".to_vec()))
    };
    let interval = |i| field(i).map(i64::from).unwrap_or(-1);
    let last = field(2);
    let expiry = last
        .zip(field(4))
        .filter(|(_, max)| *max < 99999)
        .and_then(|(a, b)| a.checked_add(b));
    let inactive = expiry.zip(field(6)).and_then(|(a, b)| a.checked_add(b));
    let display = |d| {
        if last == Some(0) {
            Ok(b"password must be changed".to_vec())
        } else {
            show(d)
        }
    };
    let unknown = commands::passwords::unknown_day(row);
    let mut dates = Vec::new();
    for (label, date) in [
        ("Last password change\t\t\t\t\t", if unknown { b"unknown".to_vec() } else { display(last)? }),
        ("Password expires\t\t\t\t\t", display(expiry)?),
        ("Password inactive\t\t\t\t\t", display(inactive)?),
        ("Account expires\t\t\t\t\t\t", show(field(7))?),
    ] {
        dates.extend([label.as_bytes(), b": ", &date, b"\n"].concat());
    }
    use std::io::Write;
    let written = std::io::stdout().write_all(&dates);
    written.map_err(|e| e.to_string())?;
    bu_sys::println!(
        "Minimum number of days between password change\t\t: {}",
        interval(3)
    );
    bu_sys::println!(
        "Maximum number of days between password change\t\t: {}",
        if unknown { -1 } else { interval(4) }
    );
    bu_sys::println!(
        "Number of days of warning before password expires\t: {}",
        interval(5)
    );
    Ok(())
}
/// The entry in shadow(5) of the caller's own account, or none if it has none. For
/// chage and expiry, which are set-group-ID shadow, as in Debian, or set-user-ID root.
/// They give that up before they say anything, because the environment names the files
/// that the names of the months come from.
fn own_entry(root: Option<&Path>, login: Option<&[u8]>, missing: Kind) -> Result<Option<Row>> {
    let (real, effective) = bu_sys::user_ids();
    if root.is_some() && (real != effective || bu_sys::real_gid() != bu_sys::effective_gid()) {
        return Err("elevated invocation refused".into());
    }
    let place = root.unwrap_or(Path::new("/"));
    if real != 0 {
        bu_sys::rights::raise_limits();
    }
    let read = |name| match ac::master::used(place) {
        true => read(place, name, 0).map(Option::unwrap_or_default).map_err(io::Error::other),
        false => fs::read(place.join("etc").join(name)),
    };
    let (users, passwords) = (read("passwd"), read("shadow"));
    // Another tree has no caller, and stands in for root's.
    let real = if root.is_some() { 0 } else { real };
    if root.is_none() {
        let group = bu_sys::real_gid();
        bu_sys::process::setresgid(group, group, group).map_err(ioerr)?;
        bu_sys::process::setresuid(real, real, real).map_err(ioerr)?;
    }
    let users = users.map_err(|_| "cannot open /etc/passwd")?;
    let rows = |text: &[u8]| -> Table {
        let lines = text.split(|&b| b == b'\n');
        lines.map(|line| line.split(|&b| b == b':').map(<[u8]>::to_vec).collect()).collect()
    };
    let users = rows(&users);
    let own = |row: &&Row| row.len() == 7 && login.map_or(parse::id(&row[2]) == Some(real), |login| row[0] == login);
    let Some(user) = users.iter().find(own) else {
        return Err(match login {
            Some(login) => missing.with(format!("user '{}' does not exist in /etc/passwd", shown(login))),
            None => missing.with("Cannot determine your user name."),
        });
    };
    if parse::id(&user[2]) != Some(real) {
        return Err("Permission denied.".into());
    }
    let passwords = match passwords {
        Err(e) if e.kind() == io::ErrorKind::NotFound && login.is_none() => return Ok(None),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(Kind::Status(15).with(NO_SHADOW));
        }
        read => read.map_err(|e| format!("cannot open /etc/shadow: {}", bu_diag::file_error(&e)))?,
    };
    Ok(rows(&passwords).into_iter().find(|row| row.len() == 9 && row[0] == user[0]))
}
/// chage by somebody who is not root.
pub fn own(args: &Args) -> Result<()> {
    if args.has("list") {
        excluded(args)?;
    }
    let [login] = args.0.operands.as_slice() else {
        return Err(Kind::Names.with("expected one name"));
    };
    if !args.has("list") {
        return Err("Permission denied.".into());
    }
    let row = own_entry(None, Some(login.as_bytes()), Kind::Status(1))?;
    list(&row.unwrap_or_else(|| vec![Vec::new(); 9]), args.has("iso8601"))
}
/// expiry: whether the caller's password, or the account, is too old.
pub fn expiry(args: &Args) -> Result<()> {
    let force = args.has("force");
    if force && args.has("check") {
        return Err(Kind::Combination.with("options -c and -f conflict"));
    }
    if !force && !args.has("check") {
        return Err(Kind::Combination.with("one of the options -c and -f is needed"));
    }
    if !args.0.operands.is_empty() {
        return Err(Kind::Combination.with("unexpected operand"));
    }
    let root = args.get("root").map(|root| store::absolute(path(root))).transpose()?;
    let root = root.as_deref();
    let Some(row) = own_entry(root, None, Kind::Status(10))? else {
        return Ok(());
    };
    let line = row.join(&b':');
    let entry = parse::Shadow::parse(&line).ok_or("invalid shadow entry")?;
    let today = ac::today();
    let (status, why) = match entry.password_age(today) {
        _ if entry.expired(today) => (3, "Your login has expired."),
        parse::PasswordAge::Inactive => (2, "Your password is inactive."),
        parse::PasswordAge::ChangeRequired => {
            let forced = entry.last_change == Some(0);
            let left = entry.last_change.zip(entry.maximum).map(|(last, max)| last.saturating_add(max));
            // The original says it only to those who get a warning before.
            let told = entry.maximum.is_some() && parse::id(entry.fields[5]).is_some();
            if force {
                bu_sys::println!("Your password has expired.  Choose a new password.");
                let _ = io::Write::flush(&mut io::stdout());
                let mut passwd = std::process::Command::new("/usr/bin/passwd");
                if let Some(root) = root {
                    passwd.arg("-R").arg(root).arg(path(&row[0]));
                }
                let error = passwd.exec();
                return Err(format!("/usr/bin/passwd: {}", bu_diag::file_error(&error)).into());
            }
            if !told {
                // The status says enough.
            } else if forced {
                bu_sys::println!("You must change your password.");
            } else if left == Some(today) {
                bu_sys::println!("Your password will expire today.");
            }
            return Err(Kind::Status(1).with(""));
        }
        parse::PasswordAge::Current => {
            let left = entry.last_change.zip(entry.maximum).map(|(last, max)| last.saturating_add(max) - today);
            if let Some(left) = left.filter(|left| parse::id(entry.fields[5]).is_some_and(|warn| *left <= warn)) {
                let when = if left == 1 { "tomorrow".into() } else { format!("in {left} days") };
                bu_sys::println!("Your password will expire {when}.");
            }
            return Ok(());
        }
    };
    if force {
        bu_sys::println!("{why}  Contact the system administrator.");
        return Err(Kind::Status(1).with(""));
    }
    Err(Kind::Status(status).with(""))
}
/// -l goes with no option that changes something.
fn excluded(args: &Args) -> Result<()> {
    match FIELDS.iter().any(|(key, _)| args.has(key)) {
        true => Err(Kind::Combination.with("do not include \"l\" with other flags")),
        false => Ok(()),
    }
}
const FIELDS: [(&str, usize); 6] = [
    ("lastday", 2),
    ("mindays", 3),
    ("maxdays", 4),
    ("warndays", 5),
    ("inactive", 6),
    ("expiredate", 7),
];
/// Whether chage has to ask, because no option says what to do.
pub fn asks(args: &Args) -> bool {
    !args.has("list") && !FIELDS.iter().any(|(key, _)| args.has(key))
}
/// Ask for each field, and give the options for those that get another value.
pub fn questions(root: &Path, args: &Args, user: &[u8]) -> Result<Vec<(&'static str, OsString)>> {
    let db = commands::snapshot(root)?;
    known(&db, args, user)?;
    let row = index(&db.passwords, user).map(|i| db.passwords[i].clone());
    let row = row.unwrap_or_else(|| empty(user));
    let user = shown(user);
    bu_sys::println!("Changing the aging information for {user}");
    bu_sys::println!("Enter the new value, or press ENTER for the default\n");
    let mut answers = vec![];
    for (key, label) in [
        ("mindays", "Minimum Password Age"),
        ("maxdays", "Maximum Password Age"),
        ("lastday", "Last Password Change (YYYY-MM-DD)"),
        ("warndays", "Password Expiration Warning"),
        ("inactive", "Password Inactive"),
        ("expiredate", "Account Expiration Date (YYYY-MM-DD)"),
    ] {
        let day = matches!(key, "lastday" | "expiredate");
        let field = FIELDS.iter().find(|(name, _)| *name == key).map(|(_, n)| &row[*n]);
        let old = match field.and_then(|field| parse::id(field)) {
            None => b"-1".to_vec(),
            Some(n) if day => format_day(n, true, &Times::current())?,
            Some(n) => n.to_string().into_bytes(),
        };
        let new = commands::profile::ask(label, &old)?;
        if new == old {
            continue;
        }
        let taken = !new.is_empty() && field_value(day, &new).is_ok();
        if !taken {
            return Err("error changing fields".into());
        }
        answers.push((key, OsString::from_vec(new)));
    }
    Ok(answers)
}
/// What a field gets from the value of an option.
fn field_value(day: bool, value: &[u8]) -> Result<Vec<u8>> {
    Ok(match value {
        _ if day => edit::expiry(value)?,
        b"-1" => Vec::new(),
        _ => edit::typed(edit::bad_number, value)?.to_string().into_bytes(),
    })
}
fn empty(user: &[u8]) -> Row {
    let mut row = vec![vec![]; 9];
    row[0] = user.to_vec();
    row
}
fn known(db: &Db, args: &Args, user: &[u8]) -> Result<()> {
    if index(&db.users, user).is_none() {
        // The reference names the file it searched: with -P db, db//etc/passwd.
        let file = match args.get("prefix") {
            Some(prefix) => format!("{}//etc/passwd", shown(prefix)),
            None => "/etc/passwd".to_owned(),
        };
        return Err(Kind::Missing.with(format!("user '{}' does not exist in {file}", shown(user))));
    }
    db.need_shadow(Kind::Status(15), NO_SHADOW)
}
pub fn change(db: &mut Db, args: &Args, user: &[u8]) -> Result<()> {
    known(db, args, user)?;
    if args.has("list") {
        excluded(args)?;
        let row = index(&db.passwords, user).map(|i| db.passwords[i].clone());
        return list(&row.unwrap_or_else(|| empty(user)), args.has("iso8601"));
    }
    let i = db.secret(user, empty)?;
    let row = &mut db.passwords[i];
    for (key, n) in FIELDS {
        if let Some(v) = args.get(key) {
            row[n] = field_value(n == 2 || n == 7, v)?;
        }
    }
    Ok(())
}
