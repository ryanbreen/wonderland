//! What a session shows to its user: the news of the day, mail, and the last login.
use super::*;
use bu_utmp::LastLogin;
use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    fs,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
};

/// pam_echo(8).
pub fn echo(call: &mut Call) -> Code {
    if call.flags.silent || call.phase == Phase::Update {
        return Code::Ignore;
    }
    let text = match call.value("file=") {
        Some(path) => match rules::bytes(Path::new(OsStr::from_bytes(path))) {
            Ok(Some(text)) => text,
            _ => return Code::Ignore,
        },
        None => call.args.join(&b' '),
    };
    let user = call.user().ok();
    let host = bu_sys::system_fields().ok().map(|[_, name, ..]| name.into_vec());
    let mut out = Vec::new();
    let mut rest = text.strip_suffix(b"\n").unwrap_or(&text);
    while let Some((&byte, after)) = rest.split_first() {
        rest = after;
        let Some((&letter, after)) = after.split_first().filter(|_| byte == b'%') else {
            out.push(byte);
            continue;
        };
        rest = after;
        let value = match letter {
            b'H' => call.item(Item::RemoteHost),
            b'h' => host.as_deref(),
            b's' => Some(call.pam.service().as_bytes()),
            b't' => call.item(Item::Terminal),
            b'U' => call.item(Item::RemoteUser),
            b'u' => user.as_deref(),
            b'%' => Some(&b"%"[..]),
            other => {
                out.push(other);
                continue;
            }
        };
        out.extend_from_slice(value.unwrap_or(b"(null)"));
    }
    call.say(&out);
    if call.phase == Phase::Check { Code::Ignore } else { Code::Success }
}

/// The largest file that is shown.
const LARGEST: u64 = 1 << 16;

/// The text of a file that the user may read too.
fn news(user: &User, path: &Path) -> Option<Vec<u8>> {
    let text = as_user(user, || {
        let file = fs::OpenOptions::new().read(true).custom_flags(rules::NONBLOCK).open(path)?;
        let about = file.metadata()?;
        if !about.is_file() || about.len() == 0 || about.len() > LARGEST {
            return Err(io::ErrorKind::InvalidData.into());
        }
        rules::whole(file)
    });
    text.ok()
}

/// pam_motd(8).
pub fn motd(call: &mut Call) -> Code {
    let Ok(user) = user(call) else {
        return Code::SessionErr;
    };
    let given = |word: &str| call.value(word).filter(|value| !value.is_empty());
    let (file, folder) = (given("motd="), given("motd_dir="));
    let usual = file.is_none() && folder.is_none();
    let files = file.unwrap_or(if usual { b"/etc/motd:/run/motd:/usr/lib/motd" } else { b"" });
    let folders = folder.unwrap_or(if usual { b"/etc/motd.d:/run/motd.d:/usr/lib/motd.d" } else { b"" });
    let paths = |list: &[u8]| -> Vec<PathBuf> {
        list.split(|&b| b == b':').filter(|path| !path.is_empty()).map(|path| OsStr::from_bytes(path).into()).collect()
    };
    call.pam.set_variable(b"MOTD_SHOWN", Some(b"pam"));
    let mut shown: Vec<PathBuf> = paths(files).into_iter().find(|path| path.exists()).into_iter().collect();
    // A name in one folder hides the same name in the next ones.
    let mut names = BTreeMap::<OsString, PathBuf>::new();
    for folder in paths(folders) {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            names.entry(entry.file_name()).or_insert(entry.path());
        }
    }
    shown.extend(names.into_values());
    for path in shown {
        if let Some(text) = news(&user, &path) {
            call.say(text.strip_suffix(b"\n").unwrap_or(&text));
        }
    }
    Code::Ignore
}

/// What a mailbox has.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mail {
    New,
    Old,
    Nothing,
}
fn mailbox(path: &Path) -> Option<Mail> {
    let about = fs::metadata(path).ok()?;
    if about.is_dir() {
        let has = |name: &str| {
            let mut entries = fs::read_dir(path.join(name)).into_iter().flatten().flatten();
            entries.any(|entry| !entry.file_name().as_bytes().starts_with(b"."))
        };
        return Some(if has("new") { Mail::New } else if has("cur") { Mail::Old } else { Mail::Nothing });
    }
    // As in the original, whole seconds: mail that came in the second of the last look is old.
    let read = about.atime() >= about.mtime();
    Some(if about.len() == 0 { Mail::Nothing } else if read { Mail::Old } else { Mail::New })
}

/// pam_mail(8).
pub fn mail(call: &mut Call) -> Code {
    let user = match user(call) {
        Ok(user) => user,
        Err(code) => return code,
    };
    let folder = call.value("dir=").filter(|dir| !dir.is_empty()).unwrap_or(b"/var/mail");
    let path = match folder.strip_prefix(b"~") {
        // The mailbox itself, in the home.
        Some(rest) => [&user.home[..], rest].concat(),
        None => {
            let mut path = folder.to_vec();
            let hash = call.number("hash=").unwrap_or(0).min(10) as usize;
            for letter in user.name.iter().take(hash) {
                path.extend([b'/', *letter]);
            }
            path.push(b'/');
            path.extend_from_slice(&user.name);
            path
        }
    };
    if !call.has("noenv") {
        call.pam.set_variable(b"MAIL", (!matches!(call.phase, Phase::Delete | Phase::Close)).then_some(&path));
    }
    let shows = match call.phase {
        Phase::Close => call.has("close"),
        Phase::Delete => false,
        _ => !call.has("nopen"),
    };
    let Some(found) = mailbox(Path::new(OsStr::from_bytes(&path))).filter(|_| shows) else {
        return Code::Success;
    };
    let (standard, quiet) = (call.has("standard"), call.has("quiet"));
    let text = match found {
        Mail::New if standard => "You have new mail.",
        Mail::New => "You have new mail in folder ",
        _ if quiet => return Code::Success,
        Mail::Old if standard => "You have mail.",
        Mail::Old => "You have old mail in folder ",
        Mail::Nothing if standard => "You do not have any new mail.",
        Mail::Nothing if call.has("empty") => "You have no mail in folder ",
        Mail::Nothing => return Code::Success,
    };
    let mut text = text.as_bytes().to_vec();
    if !standard {
        text.extend_from_slice(&path);
        text.push(b'.');
    }
    call.say(&text);
    Code::Success
}

/// pam_lastlog2(8). The database of lastlog2(8) is read, and a new login goes to the file of
/// lastlog(5).
pub fn last_login(call: &mut Call) -> Code {
    let user = match user(call) {
        Ok(user) => user,
        Err(code) => return code,
    };
    let base = call.value("database=").filter(|path| !path.is_empty()).unwrap_or(b"/var/lib/lastlog/lastlog2.db");
    let mut last = LastLogin::default();
    let read = bu_sqlite::Database::open(Path::new(OsStr::from_bytes(base))).and_then(|base| {
        base.rows("Lastlog2", &["Name", "Time", "TTY", "RemoteHost"], |mut row| {
            let (host, line) = (row.remove(3).into_text(), row.remove(2).into_text());
            let seconds = row[1].integer().unwrap_or(0);
            if row.remove(0).into_text() == user.name {
                last = LastLogin { seconds, line, host };
            }
            Ok(())
        })
    });
    if let Err(error) = read.map(drop).or_else(|error| if error.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(error) }) {
        call.log(ERROR, &why(&base.escape_ascii().to_string(), &error));
    }
    let log = Path::new(bu_utmp::LASTLOG);
    if let Ok(older) = fs::File::open(log).and_then(|mut file| LastLogin::load(&mut file, user.uid)) {
        if older.seconds > last.seconds {
            last = older;
        }
    }
    if last.seconds != 0 && !call.has("silent") {
        let mut text = format!("Last login: {}", bu_utmp::date(&bu_utmp::zone(), last.seconds, "%a %b %e %H:%M:%S %Z %Y")).into_bytes();
        for (word, field) in [(&b" from "[..], &last.host), (b" on ", &last.line)] {
            if !field.is_empty() {
                text.extend_from_slice(word);
                text.extend(field.iter().filter(|byte| !byte.is_ascii_control()));
            }
        }
        call.say(&text);
    }
    let new = LastLogin {
        seconds: bu_utmp::now(),
        line: terminal(call).to_vec(),
        host: call.item(Item::RemoteHost).unwrap_or_default().to_vec(),
    };
    match new.store(log, user.uid) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            call.log(ERROR, &why(bu_utmp::LASTLOG, &error));
            Code::SessionErr
        }
        _ => Code::Success,
    }
}
