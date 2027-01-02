//! lslogins(1). Only derive status from protected fields. Never print them.
use super::*;
use bu_utmp as ut;
use std::collections::{BTreeMap, HashMap};

/// The columns, and what the report on one account calls them.
const COLUMNS: &[(&str, &str)] = &[
    ("USER", "Username"),
    ("UID", "UID"),
    ("GECOS", "Gecos field"),
    ("HOMEDIR", "Home directory"),
    ("SHELL", "Shell"),
    ("NOLOGIN", "No login"),
    ("PWD-LOCK", "Password is locked"),
    ("PWD-EMPTY", "Password not required (empty)"),
    ("PWD-DENY", "Login by password disabled"),
    ("PWD-METHOD", "Password encryption method"),
    ("GROUP", "Primary group"),
    ("GID", "GID"),
    ("SUPP-GROUPS", "Supplementary groups"),
    ("SUPP-GIDS", "Supplementary group IDs"),
    ("LAST-LOGIN", "Last login"),
    ("LAST-TTY", "Last terminal"),
    ("LAST-HOSTNAME", "Last hostname"),
    ("FAILED-LOGIN", "Failed login"),
    ("FAILED-TTY", "Failed login terminal"),
    ("HUSHED", "Hushed"),
    ("PWD-WARN", "Password expiration warn interval"),
    ("PWD-CHANGE", "Password changed"),
    ("PWD-MIN", "Minimum change time"),
    ("PWD-MAX", "Maximum change time"),
    ("PWD-EXPIR", "Password expiration"),
    ("CONTEXT", "Security context"),
    ("PROC", "Running processes"),
];

/// The columns that hold numbers, answers, and dates end at one edge.
fn right(column: &str) -> bool {
    matches!(
        column,
        "UID" | "GID" | "PROC" | "NOLOGIN" | "HUSHED" | "LAST-LOGIN"
    ) || column.starts_with("PWD-") && column != "PWD-METHOD"
}

fn columns(a: &Args, detail: bool) -> Result<Vec<&'static str>> {
    let mut cols = vec!["UID", "USER"];
    if detail || a.has("output-all") {
        let all = COLUMNS.iter().map(|&(name, _)| name);
        // The original has no name for the primary group.
        cols = all.filter(|&name| !detail || name != "GROUP").collect();
    }
    let groups = a.0.options.iter().filter(|_| cols.len() == 2);
    let mut chosen = Vec::new();
    for opt in groups {
        let extra = match opt.name {
            "acc-expiration" => "PWD-WARN PWD-MIN PWD-MAX PWD-CHANGE PWD-EXPIR",
            "failed" => "FAILED-LOGIN FAILED-TTY",
            "supp-groups" => "GID GROUP SUPP-GIDS SUPP-GROUPS",
            "last" => "LAST-TTY LAST-HOSTNAME LAST-LOGIN",
            "pwd" => "PWD-EMPTY PWD-LOCK PWD-DENY NOLOGIN HUSHED PWD-METHOD",
            "context" => "CONTEXT",
            _ => continue,
        };
        chosen.extend(extra.split_whitespace());
    }
    cols.extend(chosen);
    if cols.len() == 2 {
        cols.extend(["PROC", "PWD-LOCK", "PWD-DENY", "LAST-LOGIN", "GECOS"])
    }
    if let Some(list) = a.get("output") {
        let list = if let Some(rest) = list.strip_prefix(b"+") {
            rest
        } else {
            cols.clear();
            list
        };
        for key in list.split(|b| *b == b',') {
            let found = COLUMNS
                .iter()
                .find(|(name, _)| name.as_bytes().eq_ignore_ascii_case(key));
            cols.push(
                found
                    .ok_or_else(|| format!("unknown column: {}", shown(key)))?
                    .0,
            )
        }
    }
    Ok(cols)
}

fn table(root: &Path, file: &str, fields: usize) -> Result<Table> {
    // Whoever may not read the file of FreeBSD has passwd(5), without the passwords.
    let master = root.join("etc").join(ac::master::NAME);
    let read = match ac::master::used(root) && file != "group" && fs::File::open(master).is_ok() {
        true => read(root, file, 0).map(Option::unwrap_or_default).map_err(io::Error::other),
        false => fs::read(root.join("etc").join(file)),
    };
    let bytes = match read {
        Ok(b) => b,
        Err(e)
            if file == "shadow"
                && matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                ) =>
        {
            return Ok(vec![]);
        }
        Err(e) => return Err(ioerr(e).into()),
    };
    Ok(bytes
        .split(|b| *b == b'\n')
        .map(|line| {
            line.split(|b| *b == b':')
                .take(fields + 1)
                .map(<[u8]>::to_vec)
                .collect::<Row>()
        })
        .filter(|r| r.len() == fields)
        .collect())
}

/// An open log, and the name to use for it in a message.
struct Log {
    file: fs::File,
    name: String,
}
impl Log {
    fn wrong(name: &str, why: io::Error) -> Failure {
        format!("{name}: {}", bu_diag::file_error(&why)).into()
    }
}
/// Where a log is below the root, and the name to use for it in a message.
fn place(root: &Path, option: Option<&[u8]>, default: &str) -> Result<(PathBuf, String)> {
    let value = option.map(path).unwrap_or_else(|| Path::new(default));
    if value
        .components()
        .any(|c| c == std::path::Component::ParentDir)
    {
        return Err("invalid log path".into());
    }
    let file = if value.is_absolute() {
        root.join(value.strip_prefix("/").unwrap())
    } else {
        value.to_path_buf()
    };
    Ok((file, shown(value.as_os_str().as_bytes()).to_string()))
}
/// The last logins of the database that lastlog2 keeps, by the name of the account.
fn last_logins(root: &Path, option: Option<&[u8]>) -> Result<HashMap<Vec<u8>, ut::LastLogin>> {
    let (file, name) = place(root, option, "/var/lib/lastlog/lastlog2.db")?;
    let mut found = HashMap::new();
    let read = bu_sqlite::Database::open(&file).and_then(|base| {
        base.rows("Lastlog2", &["Name", "Time", "TTY", "RemoteHost"], |mut row| {
            let host = row.remove(3).into_text();
            let line = row.remove(2).into_text();
            let seconds = row[1].integer().unwrap_or(0);
            found.insert(row.remove(0).into_text(), ut::LastLogin { seconds, line, host });
            Ok(())
        })
    });
    match read {
        Ok(_) => Ok(found),
        Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied) => Ok(found),
        Err(e) => Err(Log::wrong(&name, e)),
    }
}
fn logfile(root: &Path, option: Option<&[u8]>, default: &str) -> Result<Option<Log>> {
    let (file, name) = place(root, option, default)?;
    match ut::log(file, &mut ut::Terminals::new()).map(|log| log.file) {
        Ok(file) if file.metadata().is_ok_and(|m| m.is_dir()) => {
            Err(Log::wrong(&name, io::ErrorKind::IsADirectory.into()))
        }
        Ok(file) => Ok(Some(Log { file, name })),
        // As in the original, also for a file that an option names.
        Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied) => Ok(None),
        Err(e) => Err(Log::wrong(&name, e)),
    }
}

fn history(log: Option<Log>, failed: bool) -> Result<BTreeMap<Vec<u8>, ut::Record>> {
    use std::io::Read;
    let mut records = BTreeMap::new();
    if let Some(Log { mut file, name }) = log {
        let wrong = |e| Log::wrong(&name, e);
        let layout = ut::Layout::for_file(&mut file).map_err(wrong)?;
        let mut buf = vec![0; layout.size()];
        for _ in 0..file.metadata().map_err(wrong)?.len() / layout.size() as u64 {
            file.read_exact(&mut buf).map_err(wrong)?;
            let r = ut::Record::decode(&buf, layout);
            if r.active() || failed && !r.user.is_empty() {
                records.insert(r.user.clone(), r);
            }
        }
    }
    Ok(records)
}

fn process_counts(root: &Path) -> BTreeMap<u32, usize> {
    let mut counts = BTreeMap::new();
    for item in fs::read_dir(root.join("proc"))
        .into_iter()
        .flatten()
        .flatten()
    {
        if parse::id(item.file_name().as_bytes()).is_none() {
            continue;
        }
        if let Ok(data) = fs::read(item.path().join("status")) {
            if let Some(uid) = data.split(|b| *b == b'\n').find_map(|line| {
                let field = line
                    .strip_prefix(b"Uid:")?
                    .trim_ascii_start()
                    .split(u8::is_ascii_whitespace)
                    .next()?;
                parse::id(field)
            }) {
                *counts.entry(uid).or_default() += 1;
            }
        }
    }
    counts
}

/// What lslogins says of a password field. Found by giving the original fields
/// of some hundred forms.
struct Password {
    empty: bool,
    locked: bool,
    denied: bool,
    method: &'static str,
}
impl Password {
    fn new(field: &[u8]) -> Self {
        let mark = |b: &u8| matches!(b, b'!' | b'*');
        let hash = &field[field.iter().take_while(|b| mark(b)).count()..];
        let own = &field[field.iter().take_while(|&&b| b == b'!').count()..];
        let mut parts = hash.splitn(3, |&b| b == b'$').skip(1);
        let method = match (parts.next(), parts.next()) {
            (Some(name), Some(_)) => method(name),
            _ => "",
        };
        // crypt(5): the bytes that no hash has.
        let odd = |b: &u8| !b.is_ascii_graphic() || b"*!:;\\".contains(b);
        // Behind the method come at least a salt, which can be empty, and a hash.
        let rest = hash.splitn(4, |&b| b == b'$').nth(3).unwrap_or_default();
        let valid = !method.is_empty() && !rest.is_empty() && !hash.iter().any(odd);
        let marked = field.first().is_some_and(mark);
        Self {
            empty: hash.is_empty(),
            locked: field.starts_with(b"!") && (own.is_empty() || own == hash && valid),
            denied: marked && !hash.is_empty() && !valid,
            method,
        }
    }
}
/// The name for the letters between the first two dollar signs of a hash.
fn method(letters: &[u8]) -> &'static str {
    match letters {
        b"1" => "MD5",
        b"2a" | b"2y" => "Blowfish",
        b"2b" => "bcrypt",
        b"3" => "NT",
        b"5" => "SHA-256",
        b"6" => "SHA-512",
        b"7" => "scrypt",
        b"_" => "bsdicrypt",
        b"gy" => "gost-yescrypt",
        b"y" => "yescrypt",
        [_] => "unknown",
        _ => "",
    }
}
#[test]
fn password_fields() {
    let long = "$6$ab$cd";
    for (field, flags, method) in [
        ("", "100", ""),
        ("!!", "110", ""),
        ("*", "100", ""),
        ("!*", "100", ""),
        ("x", "000", ""),
        ("!x", "001", ""),
        (long, "000", "SHA-512"),
        ("!!$6$ab$cd", "010", "SHA-512"),
        ("!*$6$ab$cd", "000", "SHA-512"),
        ("!$6$$cd", "010", "SHA-512"),
        ("!$6$ab$", "001", "SHA-512"),
        ("!$6$ab$c d", "001", "SHA-512"),
        ("!$y$j9T$ab$cd", "010", "yescrypt"),
        ("!$zz$ab$cd", "001", ""),
        ("!$9$ab$cd", "010", "unknown"),
        ("$6", "000", ""),
        ("$", "000", ""),
    ] {
        let found = Password::new(field.as_bytes());
        let all = [found.empty, found.locked, found.denied].map(u8::from);
        assert_eq!(
            (
                format!("{}{}{}", all[0], all[1], all[2]).as_str(),
                found.method
            ),
            (flags, method),
            "{field}"
        );
    }
}

/// A user or a group by its number, as strtoul(3) reads one: with a blank or a
/// sign in front, in octal behind 0, and in hexadecimal behind 0x.
fn numeric(text: &[u8]) -> Option<u32> {
    let text = std::str::from_utf8(text).ok()?.trim_ascii_start();
    let (minus, digits) = match text.strip_prefix('-') {
        Some(digits) => (true, digits),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let (digits, radix) = match digits.strip_prefix("0x").or(digits.strip_prefix("0X")) {
        Some(digits) => (digits, 16),
        None if digits.len() > 1 && digits.starts_with('0') => (digits, 8),
        None => (digits, 10),
    };
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let number = u64::from_str_radix(digits, radix).ok()? as u32;
    Some(if minus { number.wrapping_neg() } else { number })
}
#[test]
fn numbers_of_users() {
    for (text, number) in [
        ("0", Some(0)),
        ("0644", Some(420)),
        ("0xbb9", Some(3001)),
        (" +3009", Some(3009)),
        ("4294970297", Some(3001)),
        ("-1", Some(u32::MAX)),
        ("08", None),
        ("3009 ", None),
        ("99999999999999999999", None),
        ("+-1", None),
        ("", None),
    ] {
        assert_eq!(numeric(text.as_bytes()), number, "{text:?}");
    }
}

/// The end of the report on one account.
const LOGS: &[u8] = b"\nLast logs:\n\n";

fn wrote(e: io::Error) -> String {
    format!("write error: {}", bu_diag::file_error(&e))
}

fn own_escapes(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for (i, &b) in text.iter().enumerate() {
        out.push(b);
        if b == b'\\' && text.get(i + 1) == Some(&b'x') {
            out.extend(b"x5c");
        }
    }
    out
}

/// Anybody can choose the comment of an account. So no cell moves the cursor, ends
/// early, or makes a shell that reads an assignment run a command.
/// `failed` says that the one account of a report has a failed login.
fn print_rows(cols: &[&str], rows: &[Row], a: &Args, detail: bool, failed: bool) -> Result<()> {
    let mut out = bu_sys::stdout();
    let assignments = a.has("export") || a.has("newline");
    let raw = a.has("raw") || a.has("print0");
    let aligned = !assignments && !raw && !a.has("colon-separate");
    let special: &[u8] = match (assignments, aligned) {
        (true, _) => b"\\\"$`",
        (_, true) => b"",
        _ => b" \\",
    };
    let shown = |cell: &Vec<u8>| match detail {
        true => cell.clone(),
        // An escape that the text has itself is told from ours.
        false if aligned => bu_table::escape(&own_escapes(cell), special),
        false => bu_table::escape(cell, special),
    };
    let rows: Vec<Row> = rows.iter().map(|row| row.iter().map(shown).collect()).collect();
    let mut widths: Vec<_> = cols
        .iter()
        .map(|s| if a.has("noheadings") { 0 } else { s.len() })
        .collect();
    for row in &rows {
        for (w, v) in widths.iter_mut().zip(row) {
            *w = (*w).max(bu_table::width(v))
        }
    }
    let heading: Row = cols
        .iter()
        .map(|s| {
            if a.has("shell") {
                s.replace('-', "_").into_bytes()
            } else {
                s.as_bytes().to_vec()
            }
        })
        .collect();
    let show_head = !rows.is_empty() && !a.has("noheadings") && !assignments && !detail;
    for row in show_head.then_some(&heading).into_iter().chain(&rows) {
        let mut line = vec![];
        for (i, v) in row.iter().enumerate() {
            if detail {
                // A failed login can have no terminal.
                if v.is_empty()
                    && !(failed && cols[i] == "FAILED-TTY")
                    && !matches!(
                        cols[i],
                        "GECOS" | "HOMEDIR" | "SHELL" | "LAST-TTY" | "LAST-HOSTNAME"
                    )
                {
                    continue;
                }
                let label = COLUMNS.iter().find(|(name, _)| *name == cols[i]);
                let label = format!("{}:", label.map(|(_, label)| label).unwrap_or(&""));
                bu_utmp::column(&mut line, label.as_bytes(), 36);
                let value = match (cols[i], v.as_slice()) {
                    ("PWD-LOCK" | "PWD-EMPTY" | "PWD-DENY" | "NOLOGIN" | "HUSHED", b"0") => {
                        b"no".as_slice()
                    }
                    ("PWD-LOCK" | "PWD-EMPTY" | "PWD-DENY" | "NOLOGIN" | "HUSHED", b"1") => {
                        b"yes".as_slice()
                    }
                    _ => v,
                };
                bu_utmp::column(&mut line, value, 36);
                line.push(b'\n');
                continue;
            }
            if i > 0 {
                line.push(if a.has("colon-separate") {
                    b':'
                } else if a.has("newline") {
                    b'\n'
                } else {
                    b' '
                })
            }
            if assignments {
                line.extend_from_slice(&heading[i]);
                line.extend_from_slice(b"=\"");
                line.extend(v);
                line.push(b'"');
            } else if aligned && right(cols[i]) && !(v.is_empty() && i + 1 == cols.len()) {
                line.resize(line.len() + widths[i] - bu_table::width(v), b' ');
                line.extend(v)
            } else if aligned && i + 1 < cols.len() {
                line.extend(v);
                line.resize(line.len() + widths[i] - bu_table::width(v), b' ')
            } else {
                line.extend(v)
            }
        }
        if detail {
            line.extend_from_slice(LOGS)
        } else {
            line.push(if a.has("print0") { 0 } else { b'\n' });
        }
        out.write_all(&line).map_err(wrote)?;
    }
    Ok(())
}
pub(super) fn run(root: &Path, a: &Args) -> Result<()> {
    let detail = match a.0.operands.as_slice() {
        [] => None,
        [s] => Some(s.as_bytes()),
        _ => {
            let text = "Only one user may be specified. Use -l for multiple users.";
            return Err(Kind::Combination.with(text));
        }
    };
    if ["colon-separate", "newline", "raw", "print0"]
        .iter()
        .filter(|k| a.has(k))
        .count()
        > 1
    {
        return Err(
            "mutually exclusive arguments: --colon-separate --newline --raw --print0".into(),
        );
    }
    let picks = ["acc-expiration", "context", "last", "pwd", "supp-groups"];
    if let Some(pick) = picks.iter().find(|k| a.has("output") && a.has(k)) {
        let mut pair = [*pick, "output"];
        pair.sort();
        let [one, two] = pair;
        return Err(format!("mutually exclusive arguments: --{one} --{two}").into());
    }
    if a.has("root") {
        trusted(root)?;
    }
    let cols = columns(a, detail.is_some())?;
    let format = a.get("time-format").unwrap_or(b"short");
    if !matches!(format, b"iso" | b"full" | b"short") {
        return Err(format!("unknown time format: {}", shown(format)).into());
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let now = now.map(|now| now.as_secs() as i64).unwrap_or_default();
    let times = bu_time::Times::current();
    let written = |zone: &bu_time::Zone, seconds, iso| {
        let part = |fmt| ut::date(zone, seconds, fmt);
        let same = |fmt| part(fmt) == ut::date(zone, now, fmt);
        // A short date says no more than it has to: the time of today, no year
        // for this one, and no time for the others.
        let short: &[u8] = match format {
            b"iso" => return part(iso).into_bytes(),
            b"full" => return part("%a %b %e %H:%M:%S %Y").into_bytes(),
            _ if same("%F") => b"%H:%M",
            _ if same("%Y") => b"%b%d/%H:%M",
            _ => b"%Y-%b%d",
        };
        // It alone has the names of the locale.
        bu_time::Timestamp::new(seconds, 0)
            .and_then(|t| zone.strftime(t, short, &times))
            .unwrap_or_else(|_| b"?".into())
    };
    let zone = zone(root);
    let date = |s| written(&zone, s, "%Y-%m-%dT%H:%M:%S%:z");
    let groups = table(root, "group", 4)?;
    let mut shadow = table(root, "shadow", 9)?;
    for row in shadow.iter_mut().filter(|row| passwords::unknown_day(row)) {
        (row[2], row[4]) = Default::default();
    }
    // The first entry of a name counts.
    let secrets: HashMap<_, _> = shadow.iter().rev().map(|row| (&row[0], row)).collect();
    let history_ok = |names: &[&str]| cols.iter().any(|s| names.contains(s));
    let last = history_ok(&["LAST-LOGIN", "LAST-TTY", "LAST-HOSTNAME"]);
    let success = history(
        if last {
            // Another tree can be that of a system with the other log.
            let own = root.join(ut::LOG.trim_start_matches('/')).try_exists().unwrap_or(true);
            logfile(root, a.get("wtmp-file"), if own { ut::LOG } else { ut::HISTORY })?
        } else {
            None
        },
        false,
    )?;
    let failed = history(
        if history_ok(&["FAILED-LOGIN", "FAILED-TTY"]) {
            logfile(root, a.get("btmp-file"), ut::FAILED)?
        } else {
            None
        },
        true,
    )?;
    let recorded = if last { last_logins(root, a.get("lastlog2-file"))? } else { HashMap::new() };
    let mut indexed = if last {
        logfile(root, a.get("lastlog-file"), ut::LASTLOG)?
    } else {
        None
    };
    let counts = if cols.contains(&"PROC") {
        process_counts(root)
    } else {
        BTreeMap::new()
    };
    // A number is an ID, and not a name of digits. The first account that has it
    // counts.
    let users = table(root, "passwd", 7)?;
    let chosen = |key: &[u8]| match numeric(key) {
        Some(id) => users.iter().position(|u| parse::id(&u[2]) == Some(id)),
        None => index(&users, key),
    };
    let chosen: Option<Vec<_>> = match (detail, a.get("logins")) {
        // One account has a report of its own, whatever -l and -g list.
        (Some(user), _) => Some(chosen(user).into_iter().collect()),
        (None, Some(list)) => Some(list.split(|b| *b == b',').filter_map(chosen).collect()),
        (None, None) => None,
    };
    let wanted_group = |g: &Row| {
        let list = a.get("groups").unwrap_or_default();
        let same = |key: &[u8]| match numeric(key) {
            Some(id) => parse::id(&g[2]) == Some(id),
            None => key == g[0],
        };
        list.split(|b| *b == b',').any(same)
    };
    let mut users: Vec<_> = users.into_iter().enumerate().collect();
    users.sort_by_key(|(_, r)| parse::id(&r[2]));
    let mut rows = Vec::new();
    let mut refused = false;
    let flag = |yes| if yes { b"1".to_vec() } else { b"0".to_vec() };
    // Both together are every account, as neither is.
    let one_kind = a.has("system-accs") != a.has("user-accs");
    let defs = if one_kind {
        let mut config = edit::Defaults::default();
        match fs::read(root.join("etc/login.defs")) {
            Ok(data) => config.parse(&data),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(ioerr(e).into()),
        }
        config
    } else {
        Default::default()
    };
    for (at, u) in users {
        let login = &u[0];
        let uid = number(&u[2])?;
        if one_kind {
            let regular = uid == 0
                || (defs.number("UID_MIN", 1000)?..=defs.number("UID_MAX", 60000)?).contains(&uid);
            let system = (defs.number("SYS_UID_MIN", 101)?..=defs.number("SYS_UID_MAX", 999)?)
                .contains(&uid);
            if !(regular && a.has("user-accs") || system && a.has("system-accs")) {
                continue;
            }
        }
        let explicit = |g: &Row| members(&g[3]).any(|v| v == login);
        let named = chosen.as_ref().map(|chosen| chosen.contains(&at));
        let listed = a.has("groups") && detail.is_none();
        let member = || listed && groups.iter().any(|g| explicit(g) && wanted_group(g));
        // -l and -g each add accounts.
        if (named.is_some() || listed) && named != Some(true) && !member() {
            continue;
        }
        let supp = |field: usize| {
            let own = groups.iter().filter(|g| explicit(g) && g[2] != u[3]);
            let mut own: Vec<_> = own.map(|g| g[field].as_slice()).collect();
            // The original lists the last one first.
            if !own.is_empty() {
                own.rotate_right(1);
            }
            own.join(&b',')
        };
        let secret = secrets.get(login).copied();
        let age = |i: usize| secret.map(|row| row[i].as_slice()).unwrap_or_default();
        let password = Password::new(age(1));
        let hist = success.get(login);
        let fail = failed.get(login);
        refused |= fail.is_some();
        let entry = if let Some(login) = recorded.get(login) {
            login.clone()
        } else if let Some(Log { file, name }) = &mut indexed {
            ut::LastLogin::load(file, uid).map_err(|e| Log::wrong(name, e))?
        } else {
            Default::default()
        };
        let mut row = Vec::new();
        for &col in &cols {
            let value = match col {
                "USER" => login.clone(),
                "UID" => u[2].clone(),
                "GID" => u[3].clone(),
                "GECOS" => u[4].clone(),
                "HOMEDIR" => u[5].clone(),
                "SHELL" => u[6].clone(),
                "GROUP" => groups
                    .iter()
                    .find(|g| g[2] == u[3])
                    .map(|g| g[0].clone())
                    .unwrap_or_default(),
                "SUPP-GIDS" => supp(2),
                "SUPP-GROUPS" => supp(0),
                "NOLOGIN" => flag(u[6].ends_with(b"/nologin") || u[6].ends_with(b"/false")),
                "HUSHED" => flag(
                    parse::absolute(&u[5])
                        && root.join(path(&u[5][1..])).join(".hushlogin").is_file(),
                ),
                "PWD-LOCK" | "PWD-EMPTY" | "PWD-DENY" if secret.is_none() => vec![],
                "PWD-LOCK" => flag(password.locked),
                "PWD-EMPTY" => flag(password.empty),
                "PWD-DENY" => flag(password.denied),
                "PWD-METHOD" => password.method.as_bytes().to_vec(),
                // No limit, as the original has it.
                "PWD-MIN" | "PWD-MAX" => match age(if col == "PWD-MIN" { 3 } else { 4 }) {
                    b"0" => vec![],
                    days => days.to_vec(),
                },
                "PWD-WARN" => age(5).to_vec(),
                "PWD-CHANGE" | "PWD-EXPIR" => {
                    parse::id(age(if col == "PWD-CHANGE" { 2 } else { 7 }))
                        .map(|n| written(&bu_time::Zone::utc(), i64::from(n) * 86400, "%F"))
                        .unwrap_or_default()
                }
                "PROC" => counts
                    .get(&uid)
                    .copied()
                    .unwrap_or_default()
                    .to_string()
                    .into_bytes(),
                "FAILED-TTY" => fail.map(|r| r.line.clone()).unwrap_or_default(),
                "FAILED-LOGIN" => fail.map(|r| date(r.seconds)).unwrap_or_default(),
                "LAST-LOGIN" => hist
                    .map(|r| r.seconds)
                    .or((entry.seconds > 0).then_some(entry.seconds))
                    .map(date)
                    .unwrap_or_default(),
                "LAST-TTY" => hist.map(|r| &r.line).unwrap_or(&entry.line).clone(),
                "LAST-HOSTNAME" => hist.map(|r| &r.host).unwrap_or(&entry.host).clone(),
                _ => vec![],
            };
            row.push(value);
        }
        rows.push(row)
    }
    if let Some(user) = detail.filter(|_| rows.is_empty()) {
        // An ID that no account has is no error to the original.
        if user.is_empty() || numeric(user).is_some() {
            return Ok(io::stdout().write_all(LOGS).map_err(wrote)?);
        }
        // The original's words.
        return Err(format!("cannot found '{}'", shown(user)).into());
    }
    print_rows(&cols, &rows, a, detail.is_some(), refused)
}
