use super::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    os::unix::fs::MetadataExt,
};

/// A path of the tree without its leading slashes.
pub(super) fn relative(path: &[u8]) -> &[u8] {
    let from = path.iter().position(|b| *b != b'/');
    from.map_or(&[], |i| &path[i..])
}

/// The items of login.defs(5) that useradd and groupadd use.
const KEYS: [&str; 25] = [
    "CREATE_HOME",
    "GID_MAX",
    "GID_MIN",
    "HOME_MODE",
    "PASS_MAX_DAYS",
    "PASS_MIN_DAYS",
    "PASS_WARN_AGE",
    "SUB_GID_COUNT",
    "SUB_GID_MAX",
    "SUB_GID_MIN",
    "SUB_UID_COUNT",
    "SUB_UID_MAX",
    "SUB_UID_MIN",
    "SYS_GID_MAX",
    "SYS_GID_MIN",
    "SYS_UID_MAX",
    "SYS_UID_MIN",
    "UID_MAX",
    "UID_MIN",
    "UMASK",
    "USERGROUPS_ENAB",
    // The two programs have no use for these, in the original either.
    "ENCRYPT_METHOD",
    "LOGIN_RETRIES",
    "LOGIN_TIMEOUT",
    "TTYPERM",
];
/// Items that change what the original does here, and nothing in this version.
const OTHER_KEYS: [&str; 5] = [
    "LASTLOG_UID_MAX",
    "MAIL_DIR",
    "MAIL_FILE",
    "MAX_MEMBERS_PER_GROUP",
    "FAILLOG_ENAB",
];

#[derive(Default)]
pub(super) struct Defaults(BTreeMap<Vec<u8>, Vec<u8>>);
impl Defaults {
    pub(super) fn load(root: &Path) -> Result<Self> {
        let mut config = Self::default();
        for file in ["login.defs", "default/useradd"] {
            if file.contains('/') {
                match fs::symlink_metadata(root.join("etc/default")) {
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                    Ok(m)
                        if m.is_dir()
                            && m.uid() == bu_sys::user_ids().1
                            && m.mode() & 0o022 == 0 => {}
                    _ => return Err(tr!("unsafe %s", "etc/default").into()),
                }
            }
            if let Some(bytes) = read(root, file, 0o644)? {
                config.parse(&bytes);
            }
            if file == "login.defs" {
                // A value can be in quotation marks there.
                for value in config.0.values_mut() {
                    let bare = |v: &[u8]| Some(v.strip_prefix(b"\"")?.strip_suffix(b"\"")?.to_vec());
                    *value = bare(value).unwrap_or(std::mem::take(value));
                }
            }
        }
        Ok(config)
    }
    /// The settings with those of each -K option in place of the file's.
    fn keyed(mut self, a: &Args) -> Result<Self> {
        for pair in a.all("key") {
            let at = pair.iter().position(|b| *b == b'=');
            let (key, value) = pair.split_at(at.ok_or(Kind::Value.with(named!("%s: -K requires KEY=VALUE")))?);
            if OTHER_KEYS.iter().any(|known| known.as_bytes() == key) {
                return Err(Kind::Value.with(tr!("-K %s is not supported", shown(key))));
            }
            if !KEYS.iter().any(|known| known.as_bytes() == key) {
                let key = shown(key);
                return Err(Kind::Value.with(tr!("configuration error - unknown item '%s' (notify administrator)", key)));
            }
            self.0.insert(key.to_vec(), value[1..].to_vec());
        }
        Ok(self)
    }
    /// The mode of a new home: HOME_MODE, or what UMASK leaves, or 0700.
    fn home_mode(&self) -> Result<u32> {
        let octal = |key: &'static str| match self.value(key, b"") {
            b"" => Ok(None),
            v => std::str::from_utf8(v)
                .ok()
                .and_then(|v| u32::from_str_radix(v, 8).ok())
                .filter(|mode| *mode <= 0o777)
                .map(Some)
                .ok_or_else(|| Kind::Value.with(tr!("invalid %s '%s'", key, shown(v)))),
        };
        Ok(match (octal("HOME_MODE")?, octal("UMASK")?) {
            (Some(mode), _) => mode,
            (None, Some(mask)) => 0o777 & !mask,
            (None, None) => 0o700,
        })
    }
    pub(super) fn parse(&mut self, bytes: &[u8]) {
        for line in bytes.split(|b| *b == b'\n') {
            let line = line.split(|b| *b == b'#').next().unwrap().trim_ascii();
            if let Some(i) = line
                .iter()
                .position(|b| b.is_ascii_whitespace() || *b == b'=')
            {
                self.0
                    .insert(line[..i].to_vec(), line[i + 1..].trim_ascii().to_vec());
            }
        }
    }
    pub(super) fn value<'a>(&'a self, key: &str, fallback: &'a [u8]) -> &'a [u8] {
        self.0
            .get(key.as_bytes())
            .map(Vec::as_slice)
            .unwrap_or(fallback)
    }
    /// An aging field of a new shadow entry. It is empty for -1, no limit, which
    /// also stands for a key that nothing sets. As in the original, a value that
    /// is no number is reported, and is no limit either.
    pub(super) fn days(&self, key: &'static str) -> Vec<u8> {
        let value = self.value(key, b"-1");
        let days = count(value).or_else(|| {
            tr!("configuration error - cannot parse %s value: '%s'", key, shown(value)).tell();
            None
        });
        days.flatten()
            .map_or(vec![], |n| n.to_string().into_bytes())
    }
    /// The rounds of the SHA methods, if a setting has them. The original picks a
    /// number between the two at random. This is the larger one.
    pub(super) fn rounds(&self) -> Option<u32> {
        let given = ["SHA_CRYPT_MIN_ROUNDS", "SHA_CRYPT_MAX_ROUNDS"].iter();
        given
            .filter_map(|key| {
                let value = self.0.get(key.as_bytes())?;
                count(value).unwrap_or_else(|| {
                    tr!("configuration error - cannot parse %s value: '%s'", key, shown(value)).tell_line();
                    None
                })
            })
            .max()
    }
    pub(super) fn number(&self, key: &str, default: u32) -> Result<u32> {
        self.0
            .get(key.as_bytes())
            .map(|v| number(v))
            .unwrap_or(Ok(default))
    }
    pub(super) fn id(
        &self,
        db: &Db,
        kind: &str,
        system: bool,
        explicit: Option<u32>,
    ) -> Result<u32> {
        let rows = if kind == "UID" { &db.users } else { &db.groups };
        let used: BTreeSet<_> = rows.iter().map(|r| number(&r[2])).collect::<Result<_>>()?;
        if let Some(id) = explicit {
            if id == 0 || used.contains(&id) || db.others.has(kind, id) {
                return Err(Kind::IdTaken.with(tr!("ID reserved or already in use")));
            }
            return Ok(id);
        }
        let range = self.range(kind, system)?;
        let mut rest: Box<dyn Iterator<Item = u32>> = if system {
            Box::new(range.rev().filter(|n| !used.contains(n)))
        } else {
            let (min, max) = range.into_inner();
            let next = used
                .range(..=max)
                .next_back()
                .map_or(1, |id| id.saturating_add(1))
                .max(min);
            Box::new((next..=max).filter(|n| *n != u32::MAX))
        };
        rest.find(|id| !db.others.has(kind, *id)).ok_or_else(|| {
            Kind::IdTaken.with(match kind {
                "UID" => named!("%s: Can't get unique UID (no more available UIDs)"),
                _ => named!("%s: Can't get unique GID (no more available GIDs)"),
            })
        })
    }

    /// The IDs that login.defs gives to new accounts or groups.
    pub(super) fn range(&self, kind: &str, system: bool) -> Result<std::ops::RangeInclusive<u32>> {
        let min = self.number(&format!("{kind}_MIN"), 1000)?;
        Ok(if system {
            let first = self.number(&format!("SYS_{kind}_MIN"), 101)?.max(1);
            first..=self.number(&format!("SYS_{kind}_MAX"), min.saturating_sub(1))?
        } else {
            min..=self.number(&format!("{kind}_MAX"), 60000)?
        })
    }
}
/// A count as login.defs(5) has one: decimal, octal behind 0, or hexadecimal
/// behind 0x. `Some(None)` is -1.
fn count(value: &[u8]) -> Option<Option<u32>> {
    let text = std::str::from_utf8(value).ok()?.trim_start();
    if text == "-1" {
        return Some(None);
    }
    let text = text.strip_prefix('+').unwrap_or(text);
    let (digits, radix) = match text.strip_prefix("0x").or(text.strip_prefix("0X")) {
        Some(digits) => (digits, 16),
        None if text.starts_with('0') => (text, 8),
        None => (text, 10),
    };
    let whole = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_hexdigit());
    let number = u32::from_str_radix(digits, radix).ok();
    number.filter(|n| whole && *n != u32::MAX).map(Some)
}
pub(super) fn insert_group(db: &mut Db, group: &[u8], gid: u32) -> Result<()> {
    if gid == 0
        || db
            .groups
            .iter()
            .any(|r| r[0] == group || parse::id(&r[2]) == Some(gid))
    {
        return Err("group or ID in use".into());
    }
    add_group(db, group, gid);
    Ok(())
}
fn add_group(db: &mut Db, group: &[u8], gid: u32) {
    db.groups.push(vec![
        group.to_vec(),
        b"x".to_vec(),
        gid.to_string().into_bytes(),
        vec![],
    ]);
    if let Some(rows) = &mut db.secrets {
        // What an earlier group of the name left is not for this one.
        rows.retain(|row| row[0] != group);
        rows.push(vec![group.to_vec(), b"!".to_vec(), vec![], vec![]]);
    }
}
pub(super) fn remove_group(db: &mut Db, i: usize) {
    let row = db.groups.remove(i);
    if let Some(rows) = &mut db.secrets {
        rows.retain(|r| r[0] != row[0]);
    }
}
pub fn group(db: &mut Db, tool: &str, a: &Args, root: &Path, old: &[u8]) -> Result<()> {
    let id = a.get("gid").map(|v| typed(bad_gid, v)).transpose()?;
    if a.has("non-unique") && id.is_none() {
        return Err(Kind::Combination.with("-o flag is only allowed with the -g flag"));
    }
    if let Some(hash) = a.get("password") {
        plain(bad_field, hash)?;
    }
    let shared = a.has("non-unique");
    if tool == "groupadd" {
        new_group(old).map_err(|_| Kind::Value.with(format!("'{}' is not a valid group name", shown(old))))?;
        if index(&db.groups, old).is_some() || db.others.gid_of(old).is_some() {
            return if a.has("force") {
                Ok(())
            } else {
                Err(present("group", old))
            };
        }
        let config = Defaults::load(root)?.keyed(a)?;
        let gid = match id {
            Some(id) if shared || free(db, "GID", id) => id,
            Some(id) if !a.has("force") => return Err(Kind::IdTaken.with(format!("GID '{id}' already exists"))),
            _ => config.id(db, "GID", a.has("system"), None)?,
        };
        add_group(db, old, gid);
        return group_fields(db, a, old);
    }
    let i = group_row(&db.groups, old)?;
    let gid = db.groups[i][2].clone();
    if tool == "groupdel" {
        if !a.has("force") {
            let user = match db.users.iter().find(|row| row[3] == gid) {
                Some(row) => Some(row[0].clone()),
                None => others::of_group(db.others.users(None), number(&gid)?)
                    .map_err(|why| text!("cannot remove group '%s': %s", shown(old), why))?,
            };
            if let Some(user) = user {
                let text = format!("cannot remove the primary group of user '{}'", shown(&user));
                return Err(Kind::InUse.with(text));
            }
        }
        if number(&gid)? == 0 {
            return Err("protected group".into());
        }
        remove_group(db, i);
        return Ok(());
    }
    if number(&gid)? == 0 {
        return Err("protected group".into());
    }
    group_fields(db, a, old)?;
    if let Some(new) = a.get("new-name").filter(|v| *v != old) {
        new_group(new)?;
        if index(&db.groups, new).is_some() || db.others.gid_of(new).is_some() {
            return Err(present("group", new));
        }
        db.groups[i][0] = new.to_vec();
        if let Some(rows) = &mut db.secrets {
            rows.retain(|row| row[0] != new);
            if let Some(j) = index(rows, old) {
                rows[j][0] = new.to_vec();
                rows[j..].rotate_left(1);
            }
        }
    }
    if let Some(id) = id {
        if id.to_string().as_bytes() != gid && !shared && !free(db, "GID", id) {
            return Err(Kind::IdTaken.with(format!("GID '{id}' already exists")));
        }
        let new = id.to_string().into_bytes();
        for u in &mut db.users {
            if u[3] == gid {
                u[3] = new.clone()
            }
        }
        db.groups[i][2] = new;
    }
    // Renaming removes the old key and appends its replacement.
    // An ID-only update keeps the record in place.
    if db.groups[i][0] != old {
        db.groups[i..].rotate_left(1);
    }
    Ok(())
}
pub(super) fn group_index(db: &Db, value: &[u8]) -> Result<usize> {
    db.groups
        .iter()
        .position(|g| g[0] == value || g[2] == value)
        .ok_or_else(|| absent("group", value))
}
/// The ID of a group, which another source of the system can have.
pub(super) fn group_id(db: &Db, value: &[u8]) -> Result<u32> {
    match group_index(db, value) {
        Ok(i) => number(&db.groups[i][2]),
        Err(absent) => {
            if let Some(gid) = db.others.gid_of(value) {
                return Ok(gid);
            }
            let gid = parse::id(value).ok_or(absent)?;
            if db.others.has("GID", gid) { Ok(gid) } else { Err(self::absent("group", value)) }
        }
    }
}
/// Whether no account or group has the ID, which `kind` says as in login.defs(5). 0 is
/// never free.
pub(super) fn free(db: &Db, kind: &str, id: u32) -> bool {
    let rows = if kind == "UID" { &db.users } else { &db.groups };
    id != 0 && !rows.iter().any(|r| parse::id(&r[2]) == Some(id)) && !db.others.has(kind, id)
}
/// A number that the original names by its kind when it is none.
pub(super) fn typed(wrong: Wrong, value: &[u8]) -> Result<u32> {
    parse::id(value).ok_or_else(|| Kind::Value.with(wrong(shown(value))))
}
fn bad_uid(v: Shown) -> Words {
    named!("%s: invalid user ID '%s'", v)
}
fn bad_gid(v: Shown) -> Words {
    named!("%s: invalid group ID '%s'", v)
}
pub(super) fn bad_number(v: Shown) -> Words {
    named!("%s: invalid numeric argument '%s'", v)
}
fn bad_field(v: Shown) -> Words {
    named!("%s: invalid field '%s'", v)
}
fn bad_comment(v: Shown) -> Words {
    named!("%s: invalid comment '%s'", v)
}
/// A value that can be a field of a record.
fn plain(wrong: Wrong, value: &[u8]) -> Result<&[u8]> {
    if value.iter().any(|b| *b == b':' || b.is_ascii_control()) {
        return Err(Kind::Value.with(wrong(shown(value))));
    }
    Ok(value)
}
/// The days of an inactive field, which -1 leaves empty.
pub(super) fn inactive(value: &[u8]) -> Result<Vec<u8>> {
    if matches!(value, b"-1" | b"") {
        return Ok(vec![]);
    }
    Ok(typed(bad_number, value)?.to_string().into_bytes())
}
pub(super) fn expiry(value: &[u8]) -> Result<Vec<u8>> {
    age::date(value).map_err(|_| Kind::Value.with(named!("%s: invalid date '%s'", shown(value))))
}
/// Of an option that stands twice, the last value counts, and the others must be right too.
/// The first wrong value in the order of the options is the one that is named.
pub(super) fn every_value(tool: &str, a: &Args, db: &Db) -> Result<()> {
    if tool == "chage" {
        return Ok(());
    }
    let group = tool.starts_with("group");
    let new = tool == "useradd";
    for option in &a.0.options {
        let Some(value) = option.value.map(std::os::unix::ffi::OsStrExt::as_bytes) else { continue };
        match option.name {
            "gid" if group => drop(typed(bad_gid, value)?),
            "gid" => drop(group_id(db, value)?),
            "groups" => every_group(tool, db, value)?,
            "comment" if new => drop(plain(bad_comment, value)?),
            "comment" => drop(plain(bad_field, value)?),
            "password" if new => drop(plain(bad_field, value)?),
            "home-dir" => drop(absolute(bad_home, trimmed(value))?),
            "home" if !value.is_empty() && !parse::absolute(value) => {
                return Err(Kind::Value.with("homedir must be an absolute path"));
            }
            "shell" if !value.is_empty() => drop(absolute(bad_shell, value)?),
            "uid" => drop(typed(bad_uid, value)?),
            "inactive" => drop(inactive(value)?),
            "expiredate" => drop(expiry(value)?),
            _ => {}
        }
    }
    Ok(())
}
/// Name each group of a list that does not exist.
fn every_group(tool: &str, db: &Db, list: &[u8]) -> Result<()> {
    let names = list.split(|b| *b == b',').filter(|_| !list.is_empty());
    let mut missing = names.filter_map(|name| group_index(db, name).err()).peekable();
    while let Some(why) = missing.next() {
        if missing.peek().is_none() {
            return Err(why);
        }
        why.report(tool);
    }
    Ok(())
}
/// A directory without the slashes at its end.
fn trimmed(dir: &[u8]) -> &[u8] {
    let end = dir.iter().rposition(|b| *b != b'/');
    end.map_or(&dir[..dir.len().min(1)], |i| &dir[..=i])
}
/// The shell of a new account where nothing sets one.
pub(super) fn usual_shell(root: &Path) -> &'static str {
    if cfg!(target_os = "freebsd") {
        return "/bin/sh";
    }
    match root.join("bin/bsh").is_file() {
        true => "/bin/bsh",
        false => "/bin/bash",
    }
}
/// Where shells are: with --prefix, which is for files under etc, on this system.
pub(super) fn system_root<'a>(a: &Args, root: &'a Path) -> &'a Path {
    if a.has("prefix") {
        Path::new("/")
    } else {
        root
    }
}
/// Warn of a shell that cannot run.
pub(super) fn check_shell(tool: &str, root: &Path, shell: &[u8]) {
    let runs = |m: fs::Metadata| m.is_file() && m.mode() & 0o111 != 0;
    let file = root.join(path(relative(shell)));
    if !shell.is_empty() && !fs::metadata(file).is_ok_and(runs) {
        // The original writes the value as it is.
        warn(tool, named!("%s: Warning: missing or non-executable shell '%s'", raw(shell)))
    }
}
/// The password and the members that groupadd and groupmod set.
fn group_fields(db: &mut Db, a: &Args, name: &[u8]) -> Result<()> {
    let i = lookup(&db.groups, name)?;
    let list = a.get("users").map(|list| {
        let mut wanted: Vec<&[u8]> = Vec::new();
        for user in members(list) {
            if index(&db.users, user).is_none() {
                return Err(Kind::Member.with(format!("Invalid member username {}", shown(user))));
            }
            if !wanted.contains(&user) {
                wanted.push(user);
            }
        }
        Ok(wanted)
    });
    if let Some(wanted) = list.transpose()? {
        // The two files can name different members, and each keeps its own.
        let secrets = db.secrets.iter_mut().flatten().filter(|row| row[0] == name);
        for row in secrets.chain([&mut db.groups[i]]) {
            if !a.has("append") {
                row[3].clear();
            }
            for user in &wanted {
                update_list(&mut row[3], user, Some(user), Some(true));
            }
        }
    }
    if let Some(hash) = a.get("password") {
        if db.secrets.is_none() {
            return Err("a group password needs /etc/gshadow, see grpconv(8)".into());
        }
        db.set_group_password(name, hash)?;
    }
    Ok(())
}
pub(super) fn update_list(list: &mut Vec<u8>, old: &[u8], new: Option<&[u8]>, include: Option<bool>) {
    if include != Some(true) && !members(list).any(|m| m == old) {
        return;
    }
    let mut items = Vec::new();
    for item in members(list) {
        if item == old {
            if include != Some(false) {
                if let Some(n) = new {
                    items.push(n)
                }
            }
        } else {
            items.push(item)
        }
    }
    if let Some(n) = new {
        if include == Some(true) && !items.contains(&n) {
            items.push(n)
        }
    }
    *list = items.join(&b',');
}
fn membership(
    db: &mut Db,
    a: &Args,
    groups: Option<&[u8]>,
    old: &[u8],
    new: Option<&[u8]>,
) -> Result<()> {
    let mut selected = BTreeSet::new();
    if let Some(groups) = groups {
        if !groups.is_empty() {
            for g in groups.split(|b| *b == b',') {
                selected.insert(group_index(db, g)?);
            }
        }
    }
    let selected: BTreeSet<_> = selected.into_iter().map(|i| db.groups[i][0].clone()).collect();
    let include = |group: &Row| {
        if selected.contains(&group[0]) {
            Some(!a.has("remove"))
        } else if groups.is_some() && !a.has("append") && !a.has("remove") {
            Some(false)
        } else {
            None
        }
    };
    // The two files can name different members, and each keeps its own.
    for g in &mut db.groups {
        let wanted = include(g);
        update_list(&mut g[3], old, new, wanted);
    }
    for s in db.secrets.iter_mut().flatten() {
        let wanted = include(s);
        update_list(&mut s[2], old, new, None);
        update_list(&mut s[3], old, new, wanted);
    }
    Ok(())
}
/// A name for a new account, or with --badname any name that a record may have.
fn login<'a>(a: &Args, tool: &str, user: &'a [u8]) -> Result<&'a [u8]> {
    if a.has("badname") {
        warn(tool, tr!("WARNING: --badname is deprecated and will be removed"));
    }
    login_name(a.has("badname"), user)
}
pub(super) fn login_name(bad: bool, user: &[u8]) -> Result<&[u8]> {
    if !bad {
        let wrong = || named!("%s: invalid user name '%s': use --badname to ignore", shown(user));
        return new_user(user).map_err(|e| e.said(|_| wrong()));
    }
    if parse::known_name(user) {
        return Ok(user);
    }
    Err(Kind::Login.with(named!("%s: invalid user name '%s'", shown(user))))
}
/// The present subuid(5) and subgid(5), of which either may be missing.
fn ranges(root: &Path) -> Result<BTreeMap<&'static str, Vec<u8>>> {
    let mut all = BTreeMap::new();
    for (file, ..) in subids::FILES {
        if let Some(text) = read(root, file, 0o644)? {
            all.insert(file, text);
        }
    }
    Ok(all)
}
/// Give a user who has none the subordinate IDs that login.defs(5) sets, in each
/// file that exists. An error comes with the kind of the IDs.
pub(super) fn give_ranges(
    db: &mut Db,
    c: &Defaults,
    root: &Path,
    user: &[u8],
) -> std::result::Result<(), (&'static str, Failure)> {
    for (file, ..) in subids::FILES {
        let (kind, name) = match file {
            "subuid" => ("user", "UID"),
            _ => ("group", "GID"),
        };
        let Some(before) = read(root, file, 0o644).map_err(|why| (kind, why.into()))? else {
            continue;
        };
        // Others of the same input can have some already.
        let (_, text) = db.subids.entry(file).or_insert_with(|| (before.clone(), before));
        let number = |end, usual| c.number(&format!("SUB_{name}_{end}"), usual).map_err(|why| (kind, why));
        let count = number("COUNT", 65536)?;
        let range = (number("MIN", 100_000)?, number("MAX", 600_100_000)?);
        if count == 0 || subids::has(text, user) {
            continue;
        }
        let at = subids::free(text, range, count).ok_or_else(|| {
            let why = match name {
                "UID" => named!("%s: Can't get unique subordinate UID range"),
                _ => named!("%s: Can't get unique subordinate GID range"),
            };
            (kind, Failure::from(why))
        })?;
        subids::give(text, user, (at, at + u64::from(count) - 1));
    }
    Ok(())
}
fn only_with(option: &'static str, other: &'static str) -> Words {
    named!("%s: %s flag is only allowed with the %s flag", option, other)
}
/// Options that cannot act here, or not together.
fn check_add(a: &Args) -> Result<()> {
    for (one, other, letters) in [
        ("user-group", "gid", ("-U", "-g")),
        ("user-group", "no-user-group", ("-U", "-N")),
        ("create-home", "no-create-home", ("-m", "-M")),
    ] {
        if a.has(one) && a.has(other) {
            let text = named!("%s: options %s and %s conflict", letters.0, letters.1);
            return Err(Kind::Combination.with(text));
        }
    }
    if a.has("non-unique") && !a.has("uid") {
        return Err(Kind::Combination.with(only_with("-o", "-u")));
    }
    if a.has("skel") && !a.has("create-home") {
        return Err(Kind::Combination.with(only_with("-k", "-m")));
    }
    Ok(())
}

/// A home to make, the mode that it gets, and where its files come from.
struct NewHome {
    path: PathBuf,
    mode: u32,
    skeletons: Vec<PathBuf>,
}
/// The files of a new account.
struct New {
    user: Vec<u8>,
    ids: ac::Ids,
    home: Option<NewHome>,
    /// An empty mailbox, for the group of mail if there is one.
    mailbox: Option<Option<u32>>,
    /// Clear the failed logins of an earlier user of the ID.
    clear: bool,
}
/// The files that follow a new name or new IDs of an account.
struct Follow {
    home: Vec<u8>,
    names: (Vec<u8>, Vec<u8>),
    ids: (ac::Ids, ac::Ids),
}
/// The owner of what already is at the place of a new home: a directory, a file, or
/// what a link leads to. It stays as it is. A link that leads nowhere is an error.
pub(super) fn home_there(root: &Path, home: &Path) -> Result<Option<u32>> {
    match fs::symlink_metadata(ac::home_path(root, home)?) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        there => there.map_err(ioerr)?,
    };
    match ac::find_home(root, home)? {
        Some(found) => Ok(Some(found.uid)),
        None => {
            let home = shown(home.as_os_str().as_bytes());
            Err(Kind::Files.with(tr!(
                "cannot create directory %s: %s",
                home,
                bu_messages::system("File exists")
            )))
        }
    }
}
/// What an edit does outside the databases. An edit only says it here, so that
/// one that is refused, or that waits for a password, has not done anything yet.
#[derive(Default)]
pub(super) struct Files {
    new: Option<New>,
    /// A home that moves, and its new place.
    moved: Option<(PathBuf, PathBuf)>,
    follow: Option<Follow>,
    removal: Option<Removal>,
}
impl Files {
    /// What comes before the databases change, and is undone if they do not.
    pub(super) fn before(&self, root: &Path) -> Result<ac::Made> {
        let mut made = ac::Made::default();
        if let Some((from, to)) = &self.moved {
            made.move_home(root, from.clone(), to.clone())
                .map_err(|why| Kind::Files.with(why))?;
        }
        let Some(new) = &self.new else {
            return Ok(made);
        };
        if let Some(home) = &new.home {
            made.create_parents(root, &home.path)?;
            match home_there(root, &home.path)? {
                Some(_) => {
                    // The same as on the command line.
                    let home = raw(home.path.as_os_str().as_bytes());
                    warn("useradd", tr!("warning: the home directory %s already exists.", home));
                    warn("useradd", tr!("Not copying any file from skel directory into it."));
                }
                None => {
                    let skeletons: Vec<_> = home.skeletons.iter().map(|dir| &**dir).collect();
                    made.fill_home(root, &home.path, new.ids, home.mode, &skeletons, &|_| false)?
                }
            }
        }
        if let Some(mail) = new.mailbox {
            made.create_mailbox(root, path(&new.user), new.ids.0, mail)?;
        }
        Ok(made)
    }
    /// What comes once the databases have changed. The account stays as it now is.
    pub(super) fn after(&self, root: &Path, tool: &str) -> Result<()> {
        if let Some(new) = self.new.as_ref().filter(|new| new.clear) {
            if let Err(e) = ac::clear_failures(root, new.ids.0) {
                let why = tr!("the failed logins of the ID were not cleared: %s", e);
                tr!("%s: warning: %s", program(tool), why).tell_line();
            }
        }
        if let Some(removal) = &self.removal {
            return removal.run(tool);
        }
        let Some(Follow { home, names, ids }) = &self.follow else {
            return Ok(());
        };
        let ((user, new), (from, to)) = (names, *ids);
        let mut failed = vec![];
        if from != to {
            failed = ac::rehome(root, path(home), from, to).unwrap_or_else(|why| vec![why]);
            if let Err(e) = ac::give_mailbox(root, path(user), from.0, to.0) {
                text!("%s: warning: the owner of the mailbox did not change: %s", program(tool), e).tell_line();
            }
        }
        if new != user {
            rename_mailbox(root, user, new, to.0);
        }
        name_files(tool, &failed);
        match failed.is_empty() {
            true => Ok(()),
            false => Err(Kind::Files.with("Failed to change ownership of the home directory")),
        }
    }
    /// Say what had to stay in the old home of an account that has moved.
    pub(super) fn left_behind(&self, tool: &str, kept: &[Message]) {
        name_files(tool, kept);
        if let (Some((from, _)), false) = (&self.moved, kept.is_empty()) {
            let from = from.as_os_str().as_bytes();
            warning(tool, &[b"warning: failed to completely remove old home directory ", from]);
        }
    }
}

/// Name the first files with which something failed.
fn name_files(tool: &str, failed: &[Message]) {
    const SHOWN: usize = 10;
    for why in failed.iter().take(SHOWN) {
        text!("%s: %s", program(tool), why).tell_line();
    }
    if failed.len() > SHOWN {
        bu_sys::eprintln!("{tool}: and {} more", failed.len() - SHOWN);
    }
}

pub(super) fn add(db: &mut Db, a: &Args, root: &Path, user: &[u8]) -> Result<Files> {
    check_add(a)?;
    let c = Defaults::load(root)?.keyed(a)?;
    let explicit = a.get("uid").map(|v| typed(bad_uid, v)).transpose()?;
    let hash = plain(bad_field, a.get("password").unwrap_or(b"!"))?.to_vec();
    let comment = plain(bad_comment, a.get("comment").unwrap_or_default())?.to_vec();
    let setting = |option, key| a.get(option).unwrap_or_else(|| c.value(key, b""));
    let system = a.has("system");
    let (inactive, expiry) = if system {
        // The defaults are for people.
        let own = |option| a.get(option).unwrap_or_default();
        (inactive(own("inactive"))?, expiry(own("expiredate"))?)
    } else {
        let days = inactive(setting("inactive", "INACTIVE"))?;
        (days, expiry(setting("expiredate", "EXPIRE"))?)
    };
    if a.has("expiredate") {
        db.need_shadow(Kind::Combination, named!("%s: shadow passwords required for -e"))?;
    }
    if a.has("inactive") {
        db.need_shadow(Kind::Combination, named!("%s: shadow passwords required for -f"))?;
    }
    if index(&db.users, user).is_some() || db.others.uid_of(user).is_some() {
        return Err(present("user", user));
    }
    login(a, "useradd", user)?;
    db.reserve_login(user)?;
    db.passwords.retain(|row| row[0] != user);
    let uid = match explicit {
        Some(id) if !a.has("non-unique") && !free(db, "UID", id) => {
            return Err(Kind::IdTaken.with(named!("%s: UID %lu is not unique", id)));
        }
        Some(id) => id,
        None => c.id(db, "UID", system, None).map_err(|e| e.and(named!("%s: can't create user")))?,
    };
    let (min, max) = (c.number("UID_MIN", 1000)?, c.number("UID_MAX", 60000)?);
    let system_max = c.number("SYS_UID_MAX", min.saturating_sub(1))?;
    if system && uid > system_max {
        let name = shown(user);
        tr!("%s warning: %s's uid %d is greater than SYS_UID_MAX %d", "useradd", name, uid, system_max).tell_line();
    } else if !system && !(min..=max).contains(&uid) {
        tr!(
            "%s warning: %s's uid %d outside of the UID_MIN %d and UID_MAX %d range.",
            "useradd",
            shown(user),
            uid,
            min,
            max
        )
        .tell_line();
    }
    let private = a.has("user-group")
        || !a.has("no-user-group") && c.value("USERGROUPS_ENAB", b"yes") != b"no";
    let gid = if let Some(value) = a.get("gid") {
        group_id(db, value)?
    } else if !private {
        group_id(db, c.value("GROUP", b"100"))?
    } else {
        if index(&db.groups, user).is_some() || db.others.gid_of(user).is_some() {
            return Err(Kind::Exists.with(named!(
                "%s: group %s exists - if you want to add this user to that group, use -g.",
                shown(user)
            )));
        }
        let gid = if !system
            && uid >= c.number("GID_MIN", 1000)?
            && uid <= c.number("GID_MAX", 60000)?
            && free(db, "GID", uid)
        {
            uid
        } else {
            let id = c.id(db, "GID", system, None);
            id.map_err(|e| e.and(named!("%s: can't create group")))?
        };
        add_group(db, user, gid);
        gid
    };
    let base = trimmed(setting("base-dir", "HOME"));
    let base = absolute(bad_base, if base.is_empty() { b"/home" } else { base })?;
    let default = [if base == b"/" { b"" } else { base }, b"/", user].concat();
    let home = trimmed(a.get("home-dir").unwrap_or(&default));
    let home = absolute(bad_home, home)?;
    let shell = a.get("shell").unwrap_or_else(|| c.value("SHELL", usual_shell(root).as_bytes()));
    if !shell.is_empty() {
        absolute(bad_shell, shell)?;
        // As in the reference, without a word about the usual shell.
        if a.has("shell") {
            check_shell("useradd", system_root(a, root), shell);
        }
    }
    db.users.push(vec![
        user.to_vec(),
        b"x".to_vec(),
        uid.to_string().into_bytes(),
        gid.to_string().into_bytes(),
        comment,
        home.to_vec(),
        shell.to_vec(),
    ]);
    let age = |key| if system { vec![] } else { c.days(key) };
    db.passwords.push(vec![
        user.to_vec(),
        hash,
        change_day().to_string().into_bytes(),
        age("PASS_MIN_DAYS"),
        age("PASS_MAX_DAYS"),
        age("PASS_WARN_AGE"),
        inactive,
        expiry,
        vec![],
    ]);
    membership(db, a, Some(setting("groups", "GROUPS")), user, Some(user))?;
    let person = !system && uid >= min;
    if (person || a.has("add-subids-for-system")) && uid <= max {
        give_ranges(db, &c, root, user).map_err(|(kind, why)| {
            let status = Kind::Status(if kind == "user" { 16 } else { 18 });
            let line = match kind {
                "user" => named!("%s: can't create subordinate user IDs"),
                _ => named!("%s: can't create subordinate group IDs"),
            };
            why.turned(status).and(line)
        })?;
    }
    let mut new = New {
        user: user.to_vec(),
        ids: (uid, gid),
        home: None,
        mailbox: None,
        clear: !a.has("no-log-init") && c.value("LOG_INIT", b"yes") != b"no",
    };
    if a.has("create-home")
        || (!a.has("no-create-home") && !system && c.value("CREATE_HOME", b"no") == b"yes")
    {
        let skeleton = |dir| absolute(bad_skeleton, trimmed(dir)).map(|d| path(d).into());
        let mut skeletons = vec![match (a.get("skel"), c.value("SKEL", b"")) {
            // The name can start from where the caller is.
            (Some(dir), _) if !dir.is_empty() && !dir.starts_with(b"/") && root == Path::new("/") => {
                std::env::current_dir().map_err(ioerr)?.join(path(trimmed(dir)))
            }
            (Some(dir), _) => skeleton(dir)?,
            (None, b"") => ac::SKELETONS[0].into(),
            (None, dir) => skeleton(dir)?,
        }];
        if !a.has("skel") {
            skeletons.push(match c.value("USRSKEL", b"") {
                b"" => ac::SKELETONS[1].into(),
                dir => skeleton(dir)?,
            });
        }
        new.home = Some(NewHome {
            path: path(home).into(),
            mode: c.home_mode()?,
            skeletons,
        });
    }
    if !system && c.value("CREATE_MAIL_SPOOL", b"no") == b"yes" {
        let mail = index(&db.groups, b"mail").and_then(|i| parse::id(&db.groups[i][2]));
        new.mailbox = Some(mail);
    }
    Ok(Files {
        new: Some(new),
        ..Files::default()
    })
}

/// Write a message of `named!` or `tr!`.
fn warn(tool: &str, text: impl Into<Words>) {
    text.into().line(tool).tell();
}
pub(super) fn warning(tool: &str, pieces: &[&[u8]]) {
    let mut err = std::io::stderr().lock();
    let _ = write!(err, "{tool}: ");
    for part in pieces {
        let _ = err.write_all(part);
    }
    let _ = writeln!(err);
}
/// A path of an account as the original shows it, with what -P names. The root of -R
/// is the original's own.
fn below(tree: Option<&[u8]>, place: &[u8]) -> Vec<u8> {
    match tree {
        None | Some(b"/") => place.to_vec(),
        Some(tree) => [tree, b"/", place].concat(),
    }
}
/// The files that go with an account. They are looked at while a refusal still
/// leaves everything as it is, and removed once the account is gone, so that its
/// user cannot add files meanwhile.
pub(super) struct Removal {
    /// The tree of -P.
    pub tree: Option<Vec<u8>>,
    user: Vec<u8>,
    /// The home as the account has it, and its place if it exists.
    home: (Vec<u8>, Option<Place>),
    mailbox: Option<Place>,
}
/// The place of a file to remove, or why it stays though the account goes.
type Place = std::result::Result<PathBuf, String>;
impl Removal {
    pub(super) fn find(
        tool: &str,
        root: &Path,
        user: &[u8],
        home: &[u8],
        uid: u32,
    ) -> Result<Self> {
        let foreign = |place: &Path| {
            let user = String::from_utf8_lossy(user);
            Err(format!("{} not owned by {user}{KEPT}", place.display()))
        };
        let mut mailbox = None;
        let mail = [b"/var/mail/", user].concat();
        // Of a link only the link goes. The original userdel wants the user to
        // own what it leads to, and the original deluser does not.
        let takes = |found: &ac::Found| found.uid == uid || found.is_link && tool == "deluser";
        if let Some(found) = ac::find_home(root, path(&mail))? {
            mailbox = Some(match takes(&found) {
                true => Ok(ac::mailbox(root, path(user))?),
                false => foreign(&found.place),
            });
        }
        let place = if home.is_empty() {
            None
        } else if ac::is_root(root, path(home))? {
            Some(match fs::metadata(root).map_err(ioerr)?.uid() == uid {
                true => Err(format!("{} is the root directory{KEPT}", root.display())),
                false => foreign(root),
            })
        } else {
            match ac::find_home(root, path(home))? {
                None => None,
                Some(found) if !takes(&found) => Some(foreign(&found.place)),
                Some(found) if found.is_dir || found.is_link && tool == "deluser" => {
                    Some(Ok(ac::home_path(root, path(home))?))
                }
                Some(found) => Some(Err(format!(
                    "{UNREMOVED}directory {}: not a directory",
                    found.place.display()
                ))),
            }
        };
        Ok(Self {
            tree: None,
            user: user.to_vec(),
            home: (home.to_vec(), place),
            mailbox,
        })
    }
    /// The files that go, as far as they are there, and the names that led to them.
    pub(super) fn places(&self) -> Vec<(PathBuf, PathBuf)> {
        let mail = [b"/var/mail/", &self.user[..]].concat();
        let all = [(&self.home.1, &self.home.0), (&self.mailbox, &mail)];
        let go = all.into_iter().filter_map(|(place, name)| Some((place.as_ref()?.as_ref().ok()?, name)));
        go.map(|(place, name)| (place.clone(), path(name).to_owned())).collect()
    }
    /// The error for a home or a mailbox that stays though the account goes.
    pub(super) fn refused(&self, tool: &str) -> Result<()> {
        let places = [&self.mailbox, &self.home.1].into_iter().flatten();
        let why: Vec<_> = places.filter_map(|place| place.as_ref().err()).cloned().collect();
        match why.is_empty() {
            true => Ok(()),
            false => Err(Kind::Files.with(why.join(&format!("\n{tool}: ")))),
        }
    }
    /// Why the home that would go is not this account's alone: it is another's too,
    /// or has another's in it, or has something mounted in it, which would go as
    /// well. One that stays in any case is not looked at. Without `mounts`, only what one
    /// user owns goes, whatever is mounted there. The `known` accounts are those of the other
    /// sources. If there can be more of them, the home can be one of theirs.
    pub(super) fn shares_home(&self, db: &Db, root: &Path, mounts: bool, known: &others::Known) -> Result<Option<Message>> {
        let (home, Some(Ok(place))) = &self.home else {
            return Ok(None);
        };
        let (theirs, unasked) = known;
        let theirs = theirs.iter().map(|user| (&user.name, &user.home));
        let others: Vec<_> = db.users.iter().map(|u| (&u[0], &u[5])).chain(theirs).collect();
        let homes: Vec<_> = others.iter().map(|(_, home)| path(home)).collect();
        if let Some(at) = ac::home_in_use(root, path(home), &homes)? {
            let (user, home) = (shown(others[at].0), ac::shown_path(place));
            return Ok(Some(text!("user '%s' has a home in %s too", user, home)));
        }
        if let Some(why) = unasked {
            return Ok(Some(text!("another user can have %s too: %s", ac::shown_path(place), why)));
        }
        // Of a link only the link goes.
        if mounts && fs::symlink_metadata(place).is_ok_and(|m| m.is_dir()) {
            if let Some(mount) = ac::mounted_in(place)? {
                return Ok(Some(text!("%s is a mount point", ac::shown_path(&mount))));
            }
        }
        Ok(None)
    }
    pub(super) fn run(&self, tool: &str) -> Result<()> {
        // Debian's deluser says nothing of what is not there.
        let absent = |what: &[u8], place: &[u8]| {
            let place = [b" (", &below(self.tree.as_deref(), place)[..], b") not found"].concat();
            warning(tool, &[&self.user, what, &place]);
            Ok(())
        };
        let mail = match &self.mailbox {
            Some(Ok(place)) => {
                fs::remove_file(place).map_err(|e| text!("%smail spool: %s", UNREMOVED, e))
            }
            // English, and written in `new`.
            Some(Err(why)) => Err(raw(why)),
            None if tool == "deluser" => Ok(()),
            None => absent(b" mail spool", &[b"/var/mail/", &self.user[..]].concat()),
        };
        let (home, place) = &self.home;
        let home = match place {
            Some(Ok(place)) => match fs::symlink_metadata(place) {
                Ok(m) if m.is_symlink() => fs::remove_file(place).map_err(ioerr),
                _ => ac::remove_home(place),
            }
                .map_err(|e| text!("%sdirectory %s: %s", UNREMOVED, ac::shown_path(place), e)),
            // English, and written in `new`.
            Some(Err(why)) => Err(raw(why)),
            None if tool == "deluser" => Ok(()),
            None => absent(b" home directory", home),
        };
        match (mail, home) {
            (Err(mail), Err(home)) => Err(text!("%s\n%s: %s", mail, program(tool), home)),
            (mail, home) => mail.and(home),
        }
        .map_err(|why| Kind::Files.with(why))
    }
}
/// The account is gone, and some of its files are not.
const UNREMOVED: &str = "error removing ";
const KEPT: &str = ", not removing";

pub(super) fn user(
    db: &mut Db,
    tool: &str,
    a: &Args,
    root: &Path,
    user: &[u8],
    live: bool,
) -> Result<Files> {
    if tool == "useradd" {
        return add(db, a, root, user);
    }
    let i = user_row(&db.users, user)?;
    let j = index(&db.passwords, user);
    let uid = number(&db.users[i][2])?;
    let home = db.users[i][5].clone();
    let deleting = tool == "userdel";
    // Somebody has to be root afterward.
    let roots = db.users.iter().filter(|u| parse::id(&u[2]) == Some(0)).count();
    if deleting && uid == 0 && (user == b"root" || roots == 1) {
        return Err("protected system account".into());
    }
    // The name, the IDs, and the home of an account stay while a process of it runs.
    let idle = || match live.then(|| ac::user_process(root, uid)).transpose()?.flatten() {
        Some(pid) => {
            let why = format!("user {} is currently used by process {pid}", shown(user));
            Err(Kind::InUse.with(why))
        }
        None => Ok(()),
    };
    if deleting {
        match idle() {
            Err(why) if why.kind == Kind::InUse && a.has("force") => why.report(tool),
            idle => idle?,
        }
        let row = db.users.remove(i);
        if let Some(j) = j {
            db.passwords.remove(j);
        }
        for (file, before) in ranges(root)? {
            let mut text = before.clone();
            subids::clear(&mut text, user);
            db.subids.insert(file, (before, text));
        }
        // The -r of userdel is about files, so no option speaks of groups.
        membership(db, &Args::none(), None, user, None)?;
        if let Some(k) = index(&db.groups, user) {
            // The reference says why the group of the user's name stays.
            let theirs = db.users.iter().any(|u| u[3] == db.groups[k][2]);
            let others = match theirs || a.has("force") {
                true => None,
                false => match others::of_group(db.others.users(Some(&row)), number(&row[3])?) {
                    Ok(other) => other.map(|_| b" is the primary group of another user and is not removed.".to_vec()),
                    Err(why) => Some([b" is not removed: ", &why[..]].concat()),
                },
            };
            let stays: Option<&[u8]> = if db.groups[k][2] != row[3] {
                Some(b" not removed because it is not the primary group of user ")
            } else if !db.groups[k][3].is_empty() {
                Some(b" not removed because it has other members.")
            } else if theirs && !a.has("force") {
                Some(b" is the primary group of another user and is not removed.")
            } else {
                others.as_deref()
            };
            if Defaults::load(root)?.value("USERGROUPS_ENAB", b"yes") != b"yes" {
                // It is a group like any other.
            } else if let Some(why) = stays {
                let of: [&[u8]; 2] = match db.groups[k][2] != row[3] {
                    true => [user, b"."],
                    false => [b"", b""],
                };
                warning(tool, &[b"group ", user, why, of[0], of[1]]);
            } else {
                remove_group(db, k)
            }
        }
        let mut files = Files::default();
        if a.has("remove") {
            let mut removal = Removal::find(tool, root, user, &home, uid)?;
            removal.tree = a.get("prefix").map(<[u8]>::to_vec);
            let mut known = db.others.users(Some(&row));
            if a.has("force") {
                known.1 = None;
            }
            if let Some(why) = removal.shares_home(db, root, true, &known)? {
                return Err(text!("shared home: %s", why).into());
            }
            files.removal = Some(removal);
        }
        return Ok(files);
    }
    let mut files = Files::default();
    check_change(a)?;
    let new = a.get("login").unwrap_or(user);
    if new != user {
        login(a, tool, new)?;
        if index(&db.users, new).is_some() || db.others.uid_of(new).is_some() {
            return Err(present("user", new));
        }
        if index(&db.passwords, new).is_some() {
            let why = format!("user '{}' already exists in /etc/shadow", shown(new));
            return Err(Kind::Exists.with(why));
        }
        db.reserve_login(new)?;
    }
    let gid = number(&db.users[i][3])?;
    let new_uid = match a.get("uid") {
        Some(v) => typed(bad_uid, v)?,
        None => uid,
    };
    if new_uid != uid && !a.has("non-unique") && !free(db, "UID", new_uid) {
        return Err(Kind::IdTaken.with(format!("UID '{new_uid}' already exists")));
    }
    let new_gid = match a.get("gid") {
        Some(v) => group_id(db, v)?,
        None => gid,
    };
    change_ranges(db, a, root, user)?;
    membership(db, a, a.get("groups"), user, Some(new))?;
    db.users[i][0] = new.to_vec();
    if new != user {
        db.renamed.push((user.to_vec(), new.to_vec()));
    }
    if let Some(j) = j {
        db.passwords[j][0] = new.to_vec();
    }
    db.users[i][2] = new_uid.to_string().into_bytes();
    db.users[i][3] = new_gid.to_string().into_bytes();
    if let Some(v) = a.get("comment") {
        db.users[i][4] = plain(bad_field, v)?.to_vec()
    }
    if let Some(v) = a.get("shell") {
        if !v.is_empty() {
            absolute(bad_shell, v)?;
            check_shell(tool, system_root(a, root), v);
        }
        db.users[i][6] = v.to_vec()
    }
    let secret = ["inactive", "expiredate", "password", "lock", "unlock"];
    if secret.iter().any(|key| a.has(key)) {
        change_secret(db, a, root, new)?;
    }
    let place = a.get("home").map(trimmed);
    if place.is_some_and(|v| !v.is_empty() && !parse::absolute(v)) {
        return Err(Kind::Value.with("homedir must be an absolute path"));
    }
    // The IDs of a range that is taken away can be those of a process in a container.
    let ranges = a.has("del-subuids") || a.has("del-subgids");
    if new != user || new_uid != uid || ranges || place.is_some_and(|v| v != home) {
        idle()?;
    }
    if let Some(v) = place {
        db.users[i][5] = v.to_vec();
        if a.has("move-home") && path(v) != path(&home) {
            let dest = ac::home_path(root, path(v));
            if let Ok(dest) = &dest {
                if dest.try_exists().map_err(ioerr)? || fs::symlink_metadata(dest).is_ok() {
                    return Err(Kind::Files.with(format!("directory {} exists", shown(v))));
                }
            }
            match ac::own_home(root, path(&home), uid)? {
                Some(_) if uid == 0 => return Err("unsafe home".into()),
                Some(old) => {
                    let dest = dest.map_err(|why| {
                        let (from, to) = (shown(&home), shown(v));
                        Kind::Files.with(text!("cannot rename directory %s to %s: %s", from, to, why))
                    })?;
                    files.moved = Some((old, dest))
                }
                None => warning(
                    "usermod",
                    &[
                        b"The previous home directory (",
                        &below(a.get("prefix"), &home),
                        b") does not exist or is inaccessible. Move cannot be completed.",
                    ],
                ),
            }
        }
    }
    files.follow = Some(Follow {
        home: db.users[i][5].clone(),
        names: (user.to_vec(), new.to_vec()),
        ids: ((uid, gid), (new_uid, new_gid)),
    });
    if new != user {
        db.users[i..].rotate_left(1);
        if let Some(j) = j {
            db.passwords[j..].rotate_left(1);
        }
    }
    Ok(files)
}

/// The changes of usermod in shadow(5). A user without an entry there gets one.
fn change_secret(db: &mut Db, a: &Args, root: &Path, user: &[u8]) -> Result<()> {
    if a.has("inactive") || a.has("expiredate") {
        db.need_shadow(Kind::Combination, "shadow passwords required for -e and -f")?;
    }
    let c = Defaults::load(root)?;
    let fresh = |user: &[u8]| commands::aging(&c, user, b"");
    let j = match ["password", "lock", "unlock"].iter().any(|key| a.has(key)) {
        true => db.password(user, fresh)?,
        false => db.secret(user, fresh)?,
    };
    if let Some(v) = a.get("inactive") {
        db.passwords[j][6] = inactive(v)?
    }
    if let Some(v) = a.get("expiredate") {
        db.passwords[j][7] = expiry(v)?
    }
    if let Some(v) = a.get("password") {
        db.passwords[j][1] = plain(bad_field, v)?.to_vec();
        db.passwords[j][2] = change_day().to_string().into_bytes()
    }
    let hash = &mut db.passwords[j][1];
    if a.has("lock") && !hash.starts_with(b"!") {
        hash.insert(0, b'!')
    }
    if a.has("unlock") && hash.starts_with(b"!") {
        if hash.len() == 1 {
            bu_sys::eprintln!(
                "usermod: unlocking the user's password would result in a passwordless account.\n\
                 You should set a password with usermod -p to unlock this user's password."
            );
        } else {
            hash.remove(0);
        }
    }
    Ok(())
}

/// Options of usermod that cannot act, or not together.
fn check_change(a: &Args) -> Result<()> {
    let about = ["root", "prefix", "badname", "append", "remove"];
    let mut options = a.0.options.iter();
    let idle = !options.any(|o| !about.contains(&o.name));
    for (one, other, text) in [
        ("append", "groups", "-a flag is only allowed with the -G flag"),
        ("remove", "groups", "-r flag is only allowed with the -G flag"),
        ("non-unique", "uid", "-o flag is only allowed with the -u flag"),
        ("move-home", "home", "-m flag is only allowed with the -d flag"),
    ] {
        if a.has(one) && !a.has(other) {
            return Err(Kind::Combination.with(text));
        }
    }
    if idle {
        return Err(Kind::Combination.with("no options"));
    }
    if a.has("append") && a.has("remove") {
        return Err(Kind::Combination.with("-r and -a are mutually exclusive flags"));
    }
    let states = ["lock", "password", "unlock"];
    if states.iter().filter(|key| a.has(key)).count() > 1 {
        return Err(Kind::Combination.with("the -L, -p, and -U flags are exclusive"));
    }
    Ok(())
}

/// The subordinate IDs that usermod takes and gives, in that order.
fn change_ranges(db: &mut Db, a: &Args, root: &Path, user: &[u8]) -> Result<()> {
    for (file, add, del) in subids::FILES {
        if !a.has(add) && !a.has(del) {
            continue;
        }
        let kind = file.trim_start_matches("sub");
        let read_range = |v| {
            subids::parse(v)
                .ok_or_else(|| Kind::Value.with(format!("invalid subordinate {kind} range '{}'", shown(v))))
        };
        // The last of a repeated option acts first.
        let taken = a.all(del).rev().map(read_range);
        let taken = taken.collect::<Result<Vec<_>>>()?;
        let given = a.all(add).rev().map(read_range);
        let given = given.collect::<Result<Vec<_>>>()?;
        let before = read(root, file, 0o644)?.ok_or_else(|| {
            let flags = if file == "subuid" { "-v or -V" } else { "-w or -W" };
            Kind::Combination.with(format!("/etc/{file} does not exist, you cannot use the flags {flags}"))
        })?;
        let mut text = before.clone();
        for range in taken {
            subids::take(&mut text, user, range);
        }
        for range in given {
            subids::give(&mut text, user, range);
        }
        db.subids.insert(file, (before, text));
    }
    Ok(())
}

/// The mailbox follows the login. One that cannot is reported, and the account
/// changes all the same.
fn rename_mailbox(root: &Path, old: &[u8], new: &[u8], uid: u32) {
    let Ok(from) = ac::mailbox(root, path(old)) else {
        return;
    };
    let Ok(m) = fs::symlink_metadata(&from) else {
        return;
    };
    if m.uid() != uid {
        let from = from.as_os_str().as_bytes();
        return warning("usermod", &[b"warning: ", from, b" not owned by ", old]);
    }
    let to = from.with_file_name(path(new));
    let known = fs::symlink_metadata(&to).is_ok();
    if known || !m.is_file() || fs::rename(&from, &to).is_err() {
        warning("usermod", &[b"warning: the mailbox of ", old, b" was not renamed"]);
    }
}

