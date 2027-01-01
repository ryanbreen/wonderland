use super::*;
use edit::Defaults;
use std::io::Read;

fn input(a: &Args) -> Result<Secret> {
    let source: Box<dyn Read> = match a.0.operands.as_slice() {
        [] => Box::new(io::stdin()),
        [file] if file.as_bytes() == b"-" => Box::new(io::stdin()),
        [file] => {
            let why = |e| format!("{}: {}", shown(file.as_bytes()), bu_diag::file_error(&e));
            Box::new(fs::File::open(file).map_err(why)?)
        }
        _ => return Err(Kind::Combination.with("expected at most one input file")),
    };
    passwords::whole(source)
}

pub(super) fn groups(root: &Path, db: &mut Db, a: &Args) -> Result<()> {
    passwords::one_form(a)?;
    let method = passwords::Method::asked("chgpasswd", a, root, &edit::Defaults::load(root)?)?;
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
        let value = &line[split + 1..];
        let hash = if a.has("encrypted") {
            if value.is_empty() || value.contains(&b':') || value.iter().any(u8::is_ascii_control) {
                return Err("invalid password field".into());
            }
            value.to_vec()
        } else {
            method.hash(value)?
        };
        db.set_group_password(group, &hash)?;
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
    let list = &mut db.groups[i][3];
    let mut secret = db.secrets.as_mut().map(|table| {
        let j = index(table, group).unwrap_or_else(|| {
            table.push(vec![group.to_vec(), b"!".to_vec(), vec![], list.clone()]);
            table.len() - 1
        });
        &mut table[j]
    });
    let lists = |list: &[u8], user: &[u8]| members(list).any(|m| m == user);
    let protected = |user| secret.as_ref().is_some_and(|row| row[2..].iter().any(|list| lists(list, user)));
    match (a.get("add"), a.get("delete")) {
        (Some(user), _) if lists(list, user) => return Err("already a member".into()),
        (_, Some(user)) if !lists(list, user) && !protected(user) => return Err("not a member".into()),
        _ => {}
    }
    // The two files can name different members, and each keeps its own.
    for list in [&mut *list].into_iter().chain(secret.as_mut().map(|row| &mut row[3])) {
        match a.get("add").or(a.get("delete")) {
            Some(user) => edit::update_list(list, user, Some(user), Some(a.has("add"))),
            None => list.clear(),
        }
    }
    if let (Some(user), Some(row)) = (a.get("delete"), secret) {
        edit::update_list(&mut row[2], user, None, None);
    }
    Ok(())
}

pub(crate) fn aging(c: &Defaults, user: &[u8], hash: &[u8]) -> Row {
    vec![
        user.to_vec(),
        hash.to_vec(),
        change_day().to_string().into_bytes(),
        c.days("PASS_MIN_DAYS"),
        c.days("PASS_MAX_DAYS"),
        c.days("PASS_WARN_AGE"),
        vec![],
        vec![],
        vec![],
    ]
}

/// The same for a password that is about to change. Nothing says when it was set, so
/// no minimum age holds it.
pub(crate) fn undated(c: &Defaults, user: &[u8], hash: &[u8]) -> Row {
    let mut row = aging(c, user, hash);
    row[2].clear();
    row
}

/// The primary group of a new account, which is made when it does not exist. With
/// --badname it can have any name that a record may have. A new group gets the
/// number of the account, if that is free and in the range.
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
    if let (None, false) = (id, value.is_empty()) {
        if let Some(gid) = db.others.gid_of(value) {
            return Ok(gid.to_string().into_bytes());
        }
    } else if let Some(id) = id {
        if db.others.has("GID", id) {
            return Ok(id.to_string().into_bytes());
        }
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
        && !db.groups.iter().any(|g| parse::id(&g[2]) == Some(uid))
        && !db.others.has("GID", uid);
    let gid = c.id(db, "GID", system, if same { Some(uid) } else { id })?;
    edit::insert_group(db, group, gid)?;
    // Nobody can join it with a password, as in the original.
    if let Some(row) = db.secrets.as_mut().and_then(|rows| rows.last_mut()) {
        row[1] = b"*".to_vec();
    }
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
    let mut method = None;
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
            absolute(bad_shell, shell).map_err(|e| format!("line {line_no}: {e}"))?;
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
        } else if db.others.uid_of(user).is_some() {
            let user = shown(user);
            return Err(format!("cannot update the entry of user {user} (not in the passwd database)").into());
        } else {
            let id = if uid.is_empty() {
                c.id(db, "UID", system, None).map_err(on_line("user"))?
            } else if let Some(id) = parse::id(uid) {
                if !edit::free(db, "UID", id) {
                    return Err(Kind::IdTaken.with("ID reserved or already in use"));
                }
                id
            } else {
                // The name of a user asks for the ID of that one, which both then have.
                let i = user_row(&db.users, uid).map_err(on_line("user"))?;
                number(&db.users[i][2])?
            };
            db.reserve_login(user)?;
            db.passwords.retain(|row| row[0] != user);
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
            db.passwords.push(aging(&c, user, b"!"));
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
            let j = db.password(user, |user| aging(&c, user, b""))?;
            let method = match &method {
                Some(method) => method,
                // The accounts of another tree can be for a system that lacks our usual method.
                None if a.has("root") => method.insert(passwords::Method::asked("newusers", a, root, &c)?),
                None => method.insert(passwords::Method::usual("newusers", root, &c)),
            };
            db.passwords[j][1] = method.hash(password)?;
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
