//! useradd -D: the settings of /etc/default/useradd.
use super::*;
use edit::Defaults;

/// The settings in the order of their listing, each with the option that
/// changes it and its value where nothing sets it.
const SETTINGS: [(&str, Option<&str>, &str); 10] = [
    ("GROUP", Some("gid"), "100"),
    ("GROUPS", None, ""),
    ("HOME", Some("base-dir"), "/home"),
    ("INACTIVE", Some("inactive"), "-1"),
    ("EXPIRE", Some("expiredate"), ""),
    ("SHELL", Some("shell"), ""),
    ("SKEL", None, "/etc/skel"),
    ("USRSKEL", None, "/usr/etc/skel"),
    ("CREATE_MAIL_SPOOL", None, "no"),
    ("LOG_INIT", None, "yes"),
];
const FILE: &str = "default/useradd";
/// The file as it was before the last change.
const BACKUP: &str = "default/useradd-";
/// What a change writes.
pub const FILES: [&str; 2] = [FILE, BACKUP];

/// Whether the options after -D change a default. Others do not go with it.
pub fn changes(a: &Args) -> Result<bool> {
    let mut any = false;
    for option in &a.0.options {
        let change = SETTINGS.iter().any(|(_, key, _)| *key == Some(option.name));
        any |= change;
        if !change && !matches!(option.name, "defaults" | "root" | "prefix") {
            let text = named!("%s: options %s and %s conflict", "-D", format_args!("--{}", option.name));
            return Err(Kind::Combination.with(text));
        }
    }
    if !a.0.operands.is_empty() {
        return Err(Kind::Combination.with(tr!("options -D and a login conflict")));
    }
    Ok(any)
}

/// Each setting with its value.
fn values(root: &Path) -> Result<Vec<(&'static str, Vec<u8>)>> {
    let config = Defaults::load(root)?;
    let shell = edit::usual_shell(root);
    let value = |(key, _, fallback): (&'static str, _, &'static str)| {
        let fallback = if key == "SHELL" { shell } else { fallback };
        (key, config.value(key, fallback.as_bytes()).to_vec())
    };
    Ok(SETTINGS.map(value).to_vec())
}

pub fn show(root: &Path) -> Result<()> {
    use std::io::Write;
    let mut out = bu_sys::stdout();
    for (key, value) in values(root)? {
        let line = [key.as_bytes(), b"=", &value, b"\n"].concat();
        out.write_all(&line).map_err(ioerr)?;
    }
    Ok(())
}

/// The value of an option, checked as useradd checks it for an account.
fn checked(root: &Path, a: &Args, key: &str, value: &[u8]) -> Result<Vec<u8>> {
    Ok(match key {
        "GROUP" => {
            let db = Db::load(root)?;
            edit::group_id(&db, value)?.to_string().into_bytes()
        }
        "HOME" => absolute(bad_base, value)?.to_vec(),
        "INACTIVE" => {
            edit::inactive(value)?;
            value.to_vec()
        }
        "EXPIRE" => {
            edit::expiry(value)?;
            value.to_vec()
        }
        _ => {
            if !value.is_empty() {
                absolute(bad_shell, value)?;
                edit::check_shell("useradd", edit::system_root(a, root), value);
            }
            value.to_vec()
        }
    })
}

/// Rewrite the lines of the settings in place, and add those that are missing.
/// Comments and other lines stay.
pub fn change(root: &Path, a: &Args) -> Result<()> {
    let _lock = ac::Lock::acquire_prefix(root)?;
    let mut values = values(root)?;
    for ((key, value), (_, option, _)) in values.iter_mut().zip(SETTINGS) {
        if let Some(new) = option.and_then(|option| a.get(option)) {
            *value = checked(root, a, key, new)?;
        }
        // A # would start a comment, and a line end another setting.
        if value.iter().any(|b| *b == b'#' || b.is_ascii_control()) {
            return Err(Kind::Value.with(named!("%s: invalid field '%s'", shown(value))));
        }
    }
    let dir = root.join("etc/default");
    if fs::symlink_metadata(&dir).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
        use std::os::unix::fs::PermissionsExt;
        fs::create_dir(&dir).map_err(ioerr)?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).map_err(ioerr)?;
    }
    let file = read(root, FILE, 0o644)?;
    let kept = file.clone();
    let old = file.unwrap_or_else(|| b"# useradd defaults file\n".to_vec());
    let mut out = Vec::new();
    let mut done = Vec::new();
    for line in old.split_inclusive(|b| *b == b'\n') {
        let known = values.iter().find(|(key, _)| {
            let rest = line.strip_prefix(key.as_bytes());
            rest.is_some_and(|rest| rest.starts_with(b"="))
        });
        match known {
            Some((key, value)) => {
                done.push(*key);
                out.extend([key.as_bytes(), b"=", value, b"\n"].concat());
            }
            None => out.extend(line),
        }
    }
    if !out.ends_with(b"\n") {
        out.push(b'\n');
    }
    for (key, value) in values.iter().filter(|(key, _)| !done.contains(key)) {
        out.extend([key.as_bytes(), b"=", value, b"\n"].concat());
    }
    if let Some(kept) = kept {
        ac::replace(root, BACKUP, &kept, 0o644, &mut || Ok(()))?;
    }
    Ok(ac::replace(root, FILE, &out, 0o644, &mut || Ok(()))?)
}
