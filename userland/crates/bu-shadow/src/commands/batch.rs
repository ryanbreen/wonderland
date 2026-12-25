use super::*;
use edit::Defaults;
use std::io::Read;

fn input(a: &Args) -> Result<Secret> {
    let mut source: Box<dyn Read> = match a.0.operands.as_slice() {
        [] => Box::new(io::stdin()),
        [file] if file.as_bytes() == b"-" => Box::new(io::stdin()),
        [file] => Box::new(fs::File::open(file).map_err(ioerr)?),
        _ => return Err(Kind::Combination.with("expected at most one input file")),
    };
    const LIMIT: usize = 1 << 20;
    let mut data = Secret(vec![0; LIMIT + 1]);
    let mut used = 0;
    while used <= LIMIT {
        let n = source.read(&mut data.0[used..]).map_err(ioerr)?;
        if n == 0 {
            data.0.truncate(used);
            return Ok(data);
        }
        used += n;
    }
    Err("batch exceeds 1 MiB".into())
}

pub(super) fn groups(db: &mut Db, a: &Args) -> Result<()> {
    passwords::one_form(a)?;
    let method = match a.has("md5") {
        true => b"MD5",
        false => a.get("crypt-method").unwrap_or(b"SHA512"),
    };
    if method != b"SHA512" {
        return Err(passwords::unsupported(method));
    }
    let rounds = a
        .get("sha-rounds")
        .map(number)
        .transpose()?
        .unwrap_or(bu_crypt::DEFAULT_ROUNDS);
    let data = input(a)?;
    for (i, line) in data.0.split_inclusive(|b| *b == b'\n').enumerate() {
        let line = line.strip_suffix(b"\n").unwrap_or(line);
        let split = line.iter().position(|b| *b == b':').ok_or_else(|| {
            format!(
                "line {}: missing new password\nchgpasswd: error detected, changes ignored",
                i + 1
            )
        })?;
        let group = &line[..split];
        group_row(&db.groups, group).map_err(|e| {
            format!(
                "line {}: {e}\nchgpasswd: error detected, changes ignored",
                i + 1
            )
        })?;
        let table = groups::protected(db);
        let row = lookup(table, group)?;
        let value = &line[split + 1..];
        table[row][1] = if a.has("encrypted") {
            if value.is_empty() || value.contains(&b':') || value.iter().any(u8::is_ascii_control) {
                return Err("invalid password field".into());
            }
            value.to_vec()
        } else {
            passwords::hash(value, rounds)?
        };
    }
    Ok(())
}

pub(super) fn membership(db: &mut Db, a: &Args, group: &[u8]) -> Result<()> {
    if ["add", "delete", "purge", "list"]
        .iter()
        .filter(|k| a.has(k))
        .count()
        != 1
    {
        return Err(Kind::Combination.with("choose one group operation"));
    }
    let i = group_row(&db.groups, group)?;
    if a.has("list") {
        let mut out = members(&db.groups[i][3]).collect::<Vec<_>>().join(&b' ');
        if !out.is_empty() {
            out.push(b' ');
        }
        out.push(b'\n');
        return Ok(io::stdout().write_all(&out).map_err(ioerr)?);
    }
    if let Some(login) = a.get("add") {
        user_row(&db.users, name(login)?)?;
    }
    let mut list = members(&db.groups[i][3]).collect::<Vec<_>>();
    if let Some(user) = a.get("add") {
        if list.contains(&user) {
            return Err("already a member".into());
        }
        list.push(user)
    } else if let Some(user) = a.get("delete") {
        let admin = db.secrets.as_ref().is_some_and(|rows| {
            rows.iter()
                .any(|r| r[0] == group && members(&r[2]).any(|m| m == user))
        });
        if !list.contains(&user) && !admin {
            return Err("not a member".into());
        }
        list.retain(|m| *m != user);
    } else {
        list.clear()
    }
    db.groups[i][3] = list.join(&b',');
    if let Some(table) = &mut db.secrets {
        let j = index(table, group).unwrap_or_else(|| {
            table.push(vec![group.to_vec(), b"!".to_vec(), vec![], vec![]]);
            table.len() - 1
        });
        table[j][3] = db.groups[i][3].clone();
        if let Some(user) = a.get("delete") {
            table[j][2] = members(&table[j][2])
                .filter(|m| *m != user)
                .collect::<Vec<_>>()
                .join(&b',');
        }
    }
    db.validate_edit()
}

pub(super) fn expiry(db: &mut Db, a: &Args, uid: u32, login: &[u8]) -> Result<()> {
    if a.has("check") && a.has("force") {
        return Err(Kind::Combination.with("options -c and -f conflict"));
    }
    if !a.has("check") && !a.has("force") {
        return Err(Kind::Combination.with("choose check or force"));
    }
    let line = db.passwords[lookup(&db.passwords, login)?].join(&b':');
    let row = parse::Shadow::parse(&line).ok_or("invalid shadow entry")?;
    let today = ac::today();
    if row.expired(today) {
        return Err("account expired".into());
    }
    match row.password_age(today) {
        parse::PasswordAge::Inactive => Err("password inactive".into()),
        parse::PasswordAge::ChangeRequired if a.has("force") => {
            passwords::change(db, a, uid, login)
        }
        parse::PasswordAge::ChangeRequired => Err(Kind::Other.with("")),
        parse::PasswordAge::Current => {
            if let (Some(last), Some(max), Some(warn)) =
                (row.last_change, row.maximum, parse::id(row.fields[5]))
            {
                let left = last.saturating_add(max).saturating_sub(today);
                if left <= warn {
                    bu_sys::println!("Your password will expire in {left} days.");
                }
            }
            Ok(())
        }
    }
}

pub(crate) fn aging(c: &Defaults, system: bool, user: &[u8], hash: &[u8]) -> Row {
    let age = |key| if system { vec![] } else { c.days(key) };
    vec![
        user.to_vec(),
        hash.to_vec(),
        change_day().to_string().into_bytes(),
        age("PASS_MIN_DAYS"),
        age("PASS_MAX_DAYS"),
        age("PASS_WARN_AGE"),
        vec![],
        vec![],
        vec![],
    ]
}

/// The primary group of a new account. One that does not exist is made, and
/// with --badname has any name that a record may have.
/// The group of a new account, which is made when it does not exist. A new
/// group gets the number of the account, if that is free and in the range.
fn primary(
    db: &mut Db,
    c: &Defaults,
    a: &Args,
    (user, uid): (&[u8], u32),
    value: &[u8],
) -> Result<Vec<u8>> {
    let system = a.has("system");
    let id = parse::id(value);
    if let Some(group) = db
        .groups
        .iter()
        .find(|g| g[0] == value || id == parse::id(&g[2]) || value.is_empty() && g[0] == user)
    {
        return Ok(group[2].clone());
    }
    let group = if id.is_some() || value.is_empty() {
        user
    } else {
        value
    };
    if !(a.has("badname") && parse::known_name(group)) {
        new_group(group)?;
    }
    let same = id.is_none()
        && c.range("GID", system)?.contains(&uid)
        && !db.groups.iter().any(|g| parse::id(&g[2]) == Some(uid));
    let gid = c.id(&db.groups, "GID", system, if same { Some(uid) } else { id })?;
    edit::insert_group(db, group, gid)?;
    Ok(gid.to_string().into_bytes())
}

/// Add or change the accounts of the input. The result is the line and the
/// account of each home that a line names.
pub(super) fn users(root: &Path, db: &mut Db, a: &Args) -> Result<Vec<(usize, usize)>> {
    let c = Defaults::load(root)?;
    let data = input(a)?;
    let system = a.has("system");
    let badname = a.has("badname");
    if badname {
        let text = b"WARNING: -b and --badname are deprecated and will be removed";
        edit::warning("newusers", &[text]);
    }
    let mut homes = Vec::new();
    for (line_no, line) in (1..).zip(data.0.split_inclusive(|b| *b == b'\n')) {
        let line = line.strip_suffix(b"\n").unwrap_or(line);
        let fields: Vec<_> = line.split(|b| *b == b':').take(8).collect();
        let &[user, password, uid, group, gecos, home, shell] = fields.as_slice() else {
            return Err(format!("line {line_no}: invalid line").into());
        };
        let old = index(&db.users, user);
        // As in the original, the reason, and then the line it is on.
        let on_line = |what: &'static str| {
            move |e: Failure| format!("{e}\nnewusers: line {line_no}: can't create {what}")
        };
        if !home.is_empty() && !parse::absolute(home) {
            return Err(format!("line {line_no}: homedir must be an absolute path").into());
        }
        if !shell.is_empty() {
            absolute("shell", shell).map_err(|e| format!("line {line_no}: {e}"))?;
        }
        let i = if let Some(i) = old {
            // An account that exists keeps its IDs, and the fields that the
            // line leaves empty.
            for (field, value) in [(4, gecos), (5, home), (6, shell)] {
                if !value.is_empty() {
                    db.users[i][field] = value.to_vec();
                }
            }
            i
        } else {
            let id = if uid.is_empty() {
                c.id(&db.users, "UID", system, None)?
            } else if let Some(id) = parse::id(uid) {
                id
            } else {
                let i = user_row(&db.users, uid).map_err(on_line("user"))?;
                number(&db.users[i][2])?
            };
            if id == 0 || db.users.iter().any(|r| parse::id(&r[2]) == Some(id)) {
                return Err(Kind::IdTaken.with("ID reserved or already in use"));
            }
            db.reserve_login(user)?;
            let gid = primary(db, &c, a, (user, id), group).map_err(on_line("group"))?;
            edit::login_name(badname, user).map_err(on_line("user"))?;
            db.users.push(vec![
                user.to_vec(),
                b"x".to_vec(),
                id.to_string().into_bytes(),
                gid,
                gecos.to_vec(),
                home.to_vec(),
                shell.to_vec(),
            ]);
            db.passwords.push(aging(&c, system, user, b"!"));
            db.users.len() - 1
        };
        if !system {
            edit::give_ranges(db, &c, root, user).map_err(|(kind, why)| {
                why.and(format!("can't find subordinate {kind} range"))
            })?;
        }
        if !home.is_empty() {
            homes.push((line_no, i));
        }
        if !password.is_empty() {
            let j = lookup(&db.passwords, user)?;
            db.passwords[j][1] = passwords::hash(password, bu_crypt::DEFAULT_ROUNDS)?;
            db.passwords[j][2] = change_day().to_string().into_bytes();
        }
    }
    Ok(homes)
}

/// Make the homes that do not exist. Without one of them no account changes.
pub(super) fn homes(root: &Path, db: &Db, homes: Vec<(usize, usize)>) -> Result<ac::Made> {
    let mut made = ac::Made::default();
    for (line, i) in homes {
        let row = &db.users[i];
        if row[5] == b"/" {
            continue;
        }
        let failed = |why: &str| format!("line {line}: mkdir {} failed: {why}", shown(&row[5]));
        let home = path(&row[5]);
        let place = ac::home_path(root, home).map_err(|e| failed(&e.to_string()))?;
        made.plain_home(root, home, place, (number(&row[2])?, number(&row[3])?))
            .map_err(|e| failed(&bu_diag::file_error(&e)))?;
    }
    Ok(made)
}
