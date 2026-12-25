use super::*;
use bu_time::{Times, Timestamp, Zone};

fn instant(day: u32) -> Result<Timestamp> {
    Timestamp::new(i64::from(day) * 86400, 0).map_err(|_| "date out of range".into())
}
fn format_day(day: u32, iso: bool, times: &Times) -> Result<Vec<u8>> {
    let format: &[u8] = if iso { b"%F" } else { b"%b %d, %Y" };
    Zone::utc()
        .strftime(instant(day)?, format, times)
        .map_err(|_| Kind::Value.with("invalid date"))
}
pub fn date(value: &[u8]) -> Result<Vec<u8>> {
    if value == b"-1" || value.is_empty() {
        return Ok(Vec::new());
    }
    if value.iter().all(u8::is_ascii_digit) {
        return Ok(number(value)?.to_string().into_bytes());
    }
    let text = std::str::from_utf8(value).map_err(|_| Kind::Value.with("invalid date"))?;
    if text.len() != 10 {
        return Err("expected YYYY-MM-DD".into());
    }
    let t = Zone::utc()
        .parse(text, instant(0)?)
        .map_err(|_| "invalid calendar date")?;
    let days = u32::try_from(t.seconds().div_euclid(86400)).map_err(|_| "date before epoch")?;
    if format_day(days, true, &bu_nls::times::C)? != text.as_bytes() {
        return Err("invalid calendar date".into());
    }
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
    let mut dates = Vec::new();
    for (label, date) in [
        ("Last password change\t\t\t\t\t", display(last)?),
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
        interval(4)
    );
    bu_sys::println!(
        "Number of days of warning before password expires\t: {}",
        interval(5)
    );
    Ok(())
}
/// The dates of the caller's own account, for a chage that is set-user-ID root. It
/// gives that up before it says anything, because the environment names the files
/// that the names of the months come from.
pub fn own(args: &Args, real: u32) -> Result<()> {
    let [login] = args.0.operands.as_slice() else {
        return Err(Kind::Combination.with("expected one name"));
    };
    let (login, root) = (login.as_bytes(), Path::new("/"));
    trusted(root)?;
    let mut db = Db::load(root)?;
    bu_sys::process::setgid(bu_sys::real_gid()).map_err(ioerr)?;
    bu_sys::process::setuid(real).map_err(ioerr)?;
    match index(&db.users, login) {
        Some(i) if number(&db.users[i][2])? != real => Err("Permission denied.".into()),
        _ => change(&mut db, args, login),
    }
}
pub fn change(db: &mut Db, args: &Args, user: &[u8]) -> Result<()> {
    if index(&db.users, user).is_none() {
        // The reference names the file it searched: with -P db, db//etc/passwd.
        let file = match args.get("prefix") {
            Some(prefix) => format!("{}//etc/passwd", shown(prefix)),
            None => "/etc/passwd".to_owned(),
        };
        return Err(Kind::Missing.with(format!("user '{}' does not exist in {file}", shown(user))));
    }
    let i = lookup(&db.passwords, user)?;
    let row = &mut db.passwords[i];
    let mut changed = false;
    for (key, n) in [
        ("lastday", 2),
        ("mindays", 3),
        ("maxdays", 4),
        ("warndays", 5),
        ("inactive", 6),
        ("expiredate", 7),
    ] {
        if let Some(v) = args.get(key) {
            if args.has("list") {
                let text = "do not include \"l\" with other flags";
                return Err(Kind::Combination.with(text));
            }
            row[n] = if n == 2 || n == 7 {
                edit::expiry(v)?
            } else if v == b"-1" {
                Vec::new()
            } else {
                edit::typed("numeric argument", v)?.to_string().into_bytes()
            };
            changed = true;
        }
    }
    if args.has("list") {
        list(row, args.has("iso8601"))
    } else if changed {
        Ok(())
    } else {
        Err("specify an aging field or --list".into())
    }
}
