//! pwconv(8), pwunconv(8), grpconv(8), and grpunconv(8) accept public password
//! fields and incomplete pairs. The normal editor deliberately refuses both. They
//! work on the lines as they are, so a line that is no entry stays where it is.
use super::*;
use check::Lines;
use std::collections::{HashMap, HashSet};

struct Pair {
    normal: &'static str,
    private: &'static str,
    normal_row: fn(&[u8]) -> Option<Row>,
    private_row: fn(&[u8]) -> Option<Row>,
    /// The command that repairs the pair.
    checker: &'static str,
}
const USERS: Pair = Pair {
    normal: "passwd",
    private: "shadow",
    normal_row: check::passwd_row,
    private_row: check::shadow_row,
    checker: "pwck",
};
const GROUPS: Pair = Pair {
    normal: "group",
    private: "gshadow",
    normal_row: check::group_row,
    private_row: check::gshadow_row,
    checker: "grpck",
};

fn open(root: &Path, name: &str) -> Result<Option<Lines>> {
    let given = Path::new("/etc").join(name);
    match Lines::read(Some(root), &given) {
        Ok(lines) => Ok(Some(lines)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot open {}: {}", given.display(), ioerr(e)).into()),
    }
}

/// The entries of a file and the index of each line. A name of two lines is an
/// error, because each of them could be the user that a password is for.
fn entries(file: &Lines, pair: &Pair) -> Result<Vec<(usize, Row)>> {
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    for (at, line) in file.lines.iter().enumerate() {
        let line = line.as_deref().unwrap_or_default();
        let Some(row) = (pair.normal_row)(line).filter(|_| !check::is_nis(line)) else {
            continue;
        };
        if !seen.insert(row[0].clone()) {
            return Err(Kind::Status(3).with(format!(
                "/etc/{} has more than one line of '{}', which {} can repair",
                pair.normal,
                shown(&row[0]),
                pair.checker
            )));
        }
        rows.push((at, row));
    }
    Ok(rows)
}

/// Move each password to the protected file, and make that file agree.
fn protect(root: &Path, pair: &Pair, mut public: Lines, hidden: Option<Lines>) -> Result<()> {
    let users = pair.normal == "passwd";
    let rows = entries(&public, pair)?;
    let names: HashSet<_> = rows.iter().map(|(_, row)| &row[0]).collect();
    let made = hidden.is_none();
    let mut hidden = hidden.unwrap_or_else(|| Lines::empty(root, pair.private));
    // The first line of a name counts, as for a login.
    let mut places: HashMap<Vec<u8>, usize> = HashMap::new();
    for at in 0..hidden.lines.len() {
        let line = hidden.lines[at].as_deref().unwrap_or_default();
        let Some(row) = (pair.private_row)(line).filter(|_| !check::is_nis(line)) else {
            continue;
        };
        if names.contains(&row[0]) {
            places.entry(row[0].clone()).or_insert(at);
        } else {
            hidden.delete(at);
        }
    }
    let defaults = match users {
        true => edit::Defaults::load(root)?,
        false => edit::Defaults::default(),
    };
    // Only root and the owner of an offline tree get here, so SOURCE_DATE_EPOCH
    // cannot move the aging of anybody else's password.
    let day = source_day().to_string().into_bytes();
    let mut added = Vec::new();
    for (at, mut row) in rows {
        let old = places.get(&row[0]).copied();
        let mut entry = match old.and_then(|at| (pair.private_row)(hidden.lines[at].as_deref()?)) {
            Some(entry) => entry,
            None if users => aging(&defaults, false, &row[0], &row[1]),
            None => vec![row[0].clone(), row[1].clone(), vec![], vec![]],
        };
        if row[1] != b"x" {
            entry[1] = row[1].clone();
        }
        if users && (row[1] != b"x" || old.is_none()) {
            entry[2] = day.clone();
        }
        if !users {
            entry[3] = row[3].clone();
        }
        match old {
            Some(at) if hidden.lines[at] != Some(entry.join(&b':')) => hidden.set(at, &entry),
            Some(_) => {}
            None => added.push(entry),
        }
        if row[1] != b"x" {
            row[1] = b"x".to_vec();
            public.set(at, &row);
        }
    }
    for entry in &added {
        hidden.add(entry);
    }
    if made {
        ac::replace(root, pair.private, &hidden.bytes(), 0o600, &mut || Ok(()))?;
        hidden.changed = false;
        hidden.was = hidden.bytes();
    }
    // The receiving copy is durable before any original value goes, so a crash
    // between the two writes leaves a conversion that can be repeated. The old
    // passwd can have a hash, so its copy is for root alone.
    check::write(&[public, hidden], if users { 0o600 } else { 0o777 })
}

/// Give each password back, and remove the protected file.
fn expose(pair: &Pair, mut public: Lines, hidden: &Lines) -> Result<()> {
    let mut passwords = HashMap::new();
    for row in hidden.lines.iter().flatten().filter_map(|line| (pair.private_row)(line)) {
        passwords.entry(row[0].clone()).or_insert(row[1].clone());
    }
    for (at, mut row) in entries(&public, pair)? {
        // Any other field than x is the password already.
        if let Some(password) = passwords.get(&row[0]).filter(|_| row[1] == b"x") {
            row[1] = password.clone();
            public.set(at, &row);
        }
    }
    check::write(&[public], 0o777)?;
    fs::remove_file(&hidden.path).map_err(ioerr)?;
    fs::File::open(hidden.path.parent().unwrap_or(Path::new("/")))
        .and_then(|dir| dir.sync_all())
        .map_err(|e| ioerr(e).into())
}

pub(super) fn run(root: &Path, tool: &str, live: bool) -> Result<()> {
    let pair = if tool.starts_with("grp") { GROUPS } else { USERS };
    let undo = tool.contains("unconv");
    if live && undo && cfg!(target_os = "breenix") {
        return Err("the programs of Breenix need a shadowed system, use -R with another tree".into());
    }
    check::locked(Some(root), &[], || {
        let public = open(root, pair.normal)?;
        let public = public.ok_or(format!("missing /etc/{}", pair.normal))?;
        match open(root, pair.private)? {
            None if undo => Ok(()),
            Some(hidden) if undo => expose(&pair, public, &hidden),
            hidden => protect(root, &pair, public, hidden),
        }
    })
}
