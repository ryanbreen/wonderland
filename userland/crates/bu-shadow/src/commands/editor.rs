//! One edit of a public file and its protected counterpart. Both private
//! copies are read and checked before either database changes.
use super::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    os::unix::{fs::OpenOptionsExt, process::ExitStatusExt},
    process::Command,
};

struct Edit<'a> {
    root: &'a Path,
    tool: &'a str,
    dir: &'a Path,
    old: &'a Db,
    group: bool,
    quiet: bool,
    files: [&'static str; 2],
    /// False for group records without a gshadow.
    paired: bool,
}

pub(super) fn edit(root: &Path, tool: &str, a: &Args, old: &Db, dir: &Path) -> Result<()> {
    if !a.0.operands.is_empty() || a.has("passwd") && a.has("group") {
        return Err(Kind::Combination.with("incompatible options"));
    }
    let group = a.has("group") || tool == "vigr" && !a.has("passwd");
    let mut files = if group {
        ["group", "gshadow"]
    } else {
        ["passwd", "shadow"]
    };
    if a.has("shadow") {
        if !group {
            old.need_shadow(Kind::Other, age::NO_SHADOW)?;
        }
        files.reverse()
    }
    let edit = Edit {
        root,
        tool,
        dir,
        old,
        group,
        quiet: a.has("quiet"),
        files,
        paired: a.has("shadow") || if group { old.secrets.is_some() } else { !old.plain },
    };
    let mut second = false;
    loop {
        let Some(result) = edit.attempt(&mut second)? else {
            if !edit.quiet {
                let _ = writeln!(std::io::stdout(), "{tool}: /etc/{} is unchanged", files[0]);
            }
            return Ok(ac::journal::accepted(dir, &files)?);
        };
        match result {
            Ok(db) => {
                publish(root, old, &db)?;
                edit.memberships(&db);
                return Ok(ac::journal::accepted(dir, &files)?);
            }
            Err(why) => {
                if !edit.ask(&format!("{why}\nEdit again?"))? {
                    return Err("the account files are unchanged".into());
                }
            }
        }
    }
}

/// The same for the accounts of FreeBSD, which are in one file. pwd_mkdb(8) looks at the
/// new one, and takes none that is wrong.
pub(super) fn edit_master(root: &Path, tool: &str, a: &Args, dir: &Path) -> Result<()> {
    use ac::master::{MODE, NAME};
    if !a.0.operands.is_empty() || a.has("shadow") {
        return Err(Kind::Combination.with(format!("passwd and shadow are one file here, {NAME}")));
    }
    let old = &Db::default();
    let edit = Edit { root, tool, dir, old, group: false, quiet: a.has("quiet"), files: [NAME; 2], paired: false };
    let before = read(root, NAME, MODE)?.ok_or_else(|| format!("missing {NAME}"))?;
    loop {
        let after = edit.open(NAME, &before)?;
        if after == before {
            if !edit.quiet {
                let _ = writeln!(std::io::stdout(), "{tool}: /etc/{NAME} is unchanged");
            }
            return Ok(ac::journal::accepted(dir, &[NAME])?);
        }
        let wrong = match ac::master::looks_wrong(&before, &after) {
            Some(why) => Failure::from(why),
            None => match replace(root, &[(NAME, MODE, after, before.clone())], &[], &mut ac::journal::no_hook) {
                Ok(()) => return Ok(ac::journal::accepted(dir, &[NAME])?),
                // The journal is at its end, so there is no second attempt. It keeps what
                // was edited.
                Err(why) => return Err(why),
            },
        };
        if !edit.ask(&format!("{wrong}\nEdit again?"))? {
            return Err("the account files are unchanged".into());
        }
    }
}

impl Edit<'_> {
    /// Edit the first file, and the second when it is wanted. The outer
    /// error ends the session, and the inner one allows another attempt.
    fn attempt(&self, second: &mut bool) -> Result<Option<Result<Db>>> {
        let [first, other] = self.files;
        let mut db = self.old.clone();
        let original = drafted(&mut db, first)?;
        let bytes = self.open(first, &original)?;
        if bytes == original && !*second {
            return Ok(None);
        }
        if let Err(why) = self.take(&mut db, &bytes, first) {
            return Ok(Some(Err(why)));
        }
        if self.paired {
            if !*second {
                self.follow(&mut db);
                let lone = self.unmatched(&db).join("\n");
                if !self.quiet || !lone.is_empty() {
                    let break_line = if lone.is_empty() { "" } else { "\n" };
                    let question = format!("{lone}{break_line}{first} changed. Edit {other} too?");
                    *second = self.ask(&question)?;
                }
            }
            if *second {
                let draft = drafted(&mut db, other)?;
                if let Err(why) = self.take(&mut db, &self.open(other, &draft)?, other) {
                    return Ok(Some(Err(why)));
                }
            }
        }
        if db == *self.old {
            return Ok(None);
        }
        // What was wrong before may stay.
        let old = self.problems(self.old);
        let mut problems = self.problems(&db);
        problems.retain(|problem| !old.contains(problem));
        Ok(Some(match problems.is_empty() {
            true => db.check(self.old).map(|()| db),
            false => Err(problems.join("\n").into()),
        }))
    }

    /// Read an edited file. A line that is no record may stay, and the edit
    /// may not add one.
    fn take(&self, db: &mut Db, bytes: &[u8], file: &'static str) -> Result<()> {
        // A file cut short inside a record has no final newline.
        if !bytes.ends_with(b"\n") {
            return Err(format!("incomplete {file} file").into());
        }
        let (rows, kept) = split(bytes, file);
        let old = self.old.kept.get(file);
        let known =
            |other: &Other| old.is_some_and(|old| old.iter().any(|own| own.line == other.line));
        if let Some(other) = kept.iter().find(|other| !known(other)) {
            // The line itself may hold a hash.
            return Err(format!("invalid {file} entry on line {}", other.number).into());
        }
        *table(db, file) = rows;
        db.kept.insert(file, kept);
        if file == "passwd" {
            db.part();
        }
        Ok(())
    }

    /// Both group files list the members. An edit of one carries over to the
    /// other, for the groups that are in both. Where the two did not agree
    /// before, or a name has several records, only the names that came or went do.
    fn follow(&self, db: &mut Db) {
        let (true, Some(secrets)) = (self.group, &mut db.secrets) else {
            return;
        };
        let public = self.files[0] == "group";
        let old = if public { Some(&self.old.groups) } else { self.old.secrets.as_ref() };
        let old = lists(old.unwrap_or(&Table::new()));
        let (edited, other) = if public { (&db.groups, secrets) } else { (&*secrets, &mut db.groups) };
        for (group, now) in lists(edited) {
            let own: Vec<_> = (0..other.len()).filter(|&at| other[at][0] == group).collect();
            let Some(&first) = own.first() else {
                continue;
            };
            let was = old.get(&group);
            if let ([now], [_]) = (&now[..], &own[..]) {
                if was.is_none_or(|was| was.len() == 1 && was[0] == other[first][3]) {
                    other[first][3].clone_from(now);
                    continue;
                }
            }
            let has = |lists: &[Vec<u8>], user: &[u8]| lists.iter().any(|list| members(list).any(|m| m == user));
            let was = was.map_or(&[][..], |was| was);
            for gone in was.iter().flat_map(|list| members(list)).filter(|user| !has(&now, user)) {
                for &at in &own {
                    edit::update_list(&mut other[at][3], gone, None, None);
                }
            }
            for new in now.iter().flat_map(|list| members(list)).filter(|user| !has(was, user)) {
                if !own.iter().any(|&at| members(&other[at][3]).any(|m| m == new)) {
                    edit::update_list(&mut other[first][3], new, Some(new), Some(true));
                }
            }
        }
    }

    fn unmatched(&self, db: &Db) -> Vec<String> {
        let (kind, public, secret, names) = if self.group {
            let Some(secrets) = &db.secrets else {
                return Vec::new();
            };
            ("group", &db.groups, secrets, ["group", "gshadow"])
        } else {
            ("user", &db.users, &db.passwords, ["passwd", "shadow"])
        };
        let lone = |rows: &Table, others: &Table, [here, there]: [&str; 2]| {
            rows.iter()
                .filter(|r| index(others, &r[0]).is_none())
                .map(|r| format!("{kind} '{}' is in {here} but not in {there}", shown(&r[0])))
                .collect::<Vec<_>>()
        };
        let mut found = lone(public, secret, names);
        found.extend(lone(secret, public, [names[1], names[0]]));
        found
    }

    fn problems(&self, db: &Db) -> Vec<String> {
        let mut found = self.unmatched(db);
        for u in &db.users {
            if !db.groups.iter().any(|g| g[2] == u[3]) {
                let (user, gid) = (shown(&u[0]), shown(&u[3]));
                found.push(format!(
                    "user '{user}' has primary group {gid}, which does not exist"
                ));
            }
        }
        if !self.group {
            return found;
        }
        let all = lists(&db.groups);
        // A change of a name with several records has an error of its own.
        for g in db.groups.iter().filter(|g| all.get(&g[0]).is_some_and(|own| own.len() == 1)) {
            let secret = db.secrets.iter().flatten().find(|s| s[0] == g[0]);
            if secret.is_some_and(|s| s[3] != g[3]) {
                let group = shown(&g[0]);
                found.push(format!("group '{group}' has other members in gshadow"));
            }
        }
        // The old files can name a user whose account is gone. An edit may
        // keep that name, and may not introduce another.
        let known: BTreeSet<_> = named(self.old).map(|(_, user)| user).collect();
        for (group, user) in named(db) {
            if index(&db.users, user).is_none() && !known.contains(user) {
                let (group, user) = (shown(group), shown(user));
                found.push(format!(
                    "group '{group}' names '{user}', who has no account"
                ));
            }
        }
        found
    }

    /// Removing or renaming an account leaves its name in the group files,
    /// where a later account of that name would take up the membership.
    fn memberships(&self, db: &Db) {
        let gone: BTreeSet<_> = named(db)
            .filter(|(_, user)| {
                index(&self.old.users, user).is_some() && index(&db.users, user).is_none()
            })
            .collect();
        for (group, user) in gone {
            bu_sys::eprintln!(
                "{}: group '{}' still names '{}', who no longer has an account; use vigr to change it",
                self.tool,
                shown(group),
                shown(user)
            );
        }
    }

    /// Ask on standard error, and take a line that starts with y as consent.
    fn ask(&self, question: &str) -> Result<bool> {
        bu_sys::eprint!("{}: {question} [y/N] ", self.tool);
        let mut answer = Vec::new();
        interruptible(|| {
            // Read by byte, so that the next editor finds the rest.
            let mut byte = [0];
            loop {
                match bu_sys::shell::read(0, &mut byte) {
                    Ok(0) => {
                        bu_sys::eprintln!();
                        return Ok(());
                    }
                    Ok(_) if byte == *b"\n" => return Ok(()),
                    Ok(_) if answer.is_empty() => answer.extend(byte),
                    Ok(_) => {}
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) => return Err(ioerr(e).into()),
                }
            }
        })?;
        Ok(matches!(answer[..], [b'y' | b'Y']))
    }

    /// Run the editor on a private copy. `bytes` fill it on the first visit.
    fn open(&self, file: &str, bytes: &[u8]) -> Result<Vec<u8>> {
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(self.dir.join(file))
        {
            Ok(mut f) => {
                f.write_all(bytes).and_then(|_| f.sync_all()).map_err(ioerr)?;
                ac::journal::shown(self.dir, file, bytes)?
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(ioerr(e).into()),
        }
        let editor = ["VISUAL", "EDITOR"]
            .iter()
            .find_map(|key| std::env::var_os(key).filter(|s| !s.is_empty()))
            .unwrap_or_else(|| if cfg!(target_os = "freebsd") { "/usr/bin/vi" } else { "/bin/vi" }.into());
        // The shell reads it, so it can have arguments. A path alone takes the
        // shell's place.
        let plain = |b: &u8| b.is_ascii_alphanumeric() || b"/._+-".contains(b);
        let alone = editor.as_bytes().iter().all(plain);
        let mut line = OsString::from(if alone { "exec " } else { "" });
        line.push(&editor);
        line.push(format!(" {file}"));
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c")
            .arg(line)
            .current_dir(self.dir)
            .env("TMPDIR", fs::canonicalize(self.dir).map_err(ioerr)?);
        let status = interruptible(|| Ok(cmd.status().map_err(ioerr)?))?;
        if !status.success() {
            let (code, end) = match status.code() {
                Some(code) => (code as u8, format!("returned with status {code}")),
                None => {
                    let signal = status.signal().unwrap_or_default();
                    (1, format!("killed by signal {signal}"))
                }
            };
            let why = Kind::Status(code).with(format!("{} {end}", editor.display()));
            if !self.quiet {
                let _ = writeln!(std::io::stdout(), "{}: /etc/{file} is unchanged", self.tool);
            }
            return Err(why);
        }
        read(
            self.root,
            &format!(".account-edit-{}/{file}", std::process::id()),
            0o600,
        )?
        .ok_or_else(|| "missing edited file".into())
    }
}

/// Let a signal end the session normally while it waits for the user. The
/// cleanup process keeps its mask and handles the abandoned files.
pub(super) fn interruptible<T>(wait: impl FnOnce() -> Result<T>) -> Result<T> {
    let blocked = bu_sys::SignalSet::current().map_err(ioerr)?;
    bu_sys::SignalSet::default().restore().map_err(ioerr)?;
    let result = wait();
    blocked.restore().map_err(ioerr)?;
    result
}

fn table<'a>(db: &'a mut Db, file: &str) -> &'a mut Table {
    match file {
        "passwd" => &mut db.users,
        "shadow" => &mut db.passwords,
        "group" => &mut db.groups,
        _ => groups::protected(db),
    }
}

/// What the editor shows.
fn drafted(db: &mut Db, file: &str) -> Result<Vec<u8>> {
    let rows = match file {
        "passwd" => db.public().into_owned(),
        _ => table(db, file).clone(),
    };
    Ok(db.bytes(&rows, &rows, file))
}

/// The lists of members of each group, one for each of its records.
fn lists(rows: &Table) -> BTreeMap<Vec<u8>, Vec<Vec<u8>>> {
    let mut found = BTreeMap::<_, Vec<_>>::new();
    for row in rows {
        found.entry(row[0].clone()).or_default().push(row[3].clone());
    }
    found
}

/// Each group's members and administrators.
fn named(db: &Db) -> impl Iterator<Item = (&[u8], &[u8])> {
    db.groups.iter().flat_map(|g| {
        let secret = db.secrets.iter().flatten().filter(|s| s[0] == g[0]);
        let admins = secret.flat_map(|s| members(&s[2]));
        members(&g[3]).chain(admins).map(|user| (&g[0][..], user))
    })
}

fn shown(name: &[u8]) -> std::path::Display<'_> {
    path(name).display()
}

/// Two records of one name have their members between them in one of gshadow, which
/// loses none of them when another group changes.
#[test]
fn members_of_a_repeated_group_stay() {
    let db = |group: &[u8], gshadow: &[u8]| Db {
        groups: split(group, "group").0,
        secrets: Some(split(gshadow, "gshadow").0),
        ..Db::default()
    };
    let old = db(b"dup:x:20:ann\ndup:x:21:bob\none:x:22:cid\n", b"dup:!::bob,ann\none:!::cid\n");
    let of = |group, files| Edit {
        root: Path::new("/"),
        tool: "vigr",
        dir: Path::new("/"),
        old: &old,
        group,
        quiet: true,
        files,
        paired: true,
    };
    let mut new = db(b"dup:x:20:ann\ndup:x:21:\none:x:22:cid,ann\n", b"dup:!::bob,ann\none:!::cid\n");
    of(true, ["group", "gshadow"]).follow(&mut new);
    assert_eq!(new.secrets, db(b"", b"dup:!::ann\none:!::cid,ann\n").secrets);
    let mut new = db(b"dup:x:20:ann\ndup:x:21:bob\none:x:22:cid\n", b"dup:!::ann,eve\none:!::cid\n");
    of(true, ["gshadow", "group"]).follow(&mut new);
    assert_eq!(new.groups, db(b"dup:x:20:ann,eve\ndup:x:21:\none:x:22:cid\n", b"").groups);
}
