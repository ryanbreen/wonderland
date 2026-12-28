//! chroot(1), passwd(5), group(5). Resolve identities again inside the root.
#![forbid(unsafe_code)]
use bu_run::*;
use bu_sys::{accounts, process};
use std::{
    ffi::{CString, OsStr},
    fs, io,
    os::unix::ffi::OsStrExt,
    path::Path,
    process::Command,
};
struct Identity {
    uid: Option<u32>,
    gid: Option<u32>,
    groups: Option<Vec<u32>>,
}
fn id(s: &[u8]) -> Option<u32> {
    std::str::from_utf8(s)
        .ok()?
        .parse::<u32>()
        .ok()
        .filter(|&n| n != u32::MAX)
}
fn resolve(spec: &[u8], list: Option<&[u8]>) -> Result<Identity, String> {
    // The error is what a message has after the name.
    let gid_for = |s: &[u8]| {
        let named = accounts::Table::Groups.named_id(s).map_err(|why| format!(": {why}"))?;
        named.or_else(|| id(s)).ok_or_else(String::new)
    };
    let mut parts = spec.splitn(2, |&c| c == b':');
    let user = parts.next().unwrap();
    let group_name = parts.next().unwrap_or_default();
    let named = accounts::named_user(user).map_err(|why| format!("invalid user: {why}"))?;
    let entry = named.or_else(|| accounts::user_by_id(id(user)?));
    let uid = if user.is_empty() {
        None
    } else {
        Some(
            entry
                .as_ref()
                .map(|p| p.uid)
                .or_else(|| id(user))
                .ok_or("invalid user")?,
        )
    };
    let gid = if !group_name.is_empty() {
        Some(gid_for(group_name).map_err(|why| format!("invalid group{why}"))?)
    } else if uid.is_some() {
        Some(
            entry
                .as_ref()
                .ok_or_else(|| format!("no group specified for unknown uid: {}", uid.unwrap_or(0)))?
                .gid,
        )
    } else {
        None
    };
    let groups = match list {
        Some([]) => Some(vec![]),
        Some(raw) => {
            let names = raw.split(|&c| c == b',').filter(|name| !name.is_empty());
            let (mut groups, mut wrong) = (Vec::new(), Vec::new());
            for name in names {
                match gid_for(name) {
                    Ok(gid) => groups.push(gid),
                    Err(why) => wrong.push(format!(
                        "invalid group {}{why}",
                        bu_quote::locale(OsStr::from_bytes(name))
                    )),
                }
            }
            if !wrong.is_empty() {
                return Err(wrong.join("\nchroot: "));
            }
            Some(groups)
        }
        None if uid.is_some() => Some(match &entry {
            Some(user) => {
                // The group that was asked for stands in for the account's own.
                let groups = accounts::User { gid: gid.unwrap_or(user.gid), ..user.clone() }.group_ids();
                #[cfg(target_os = "macos")]
                let groups = bu_sys::identity::limit_credential_groups(groups).map_err(|_| "cannot determine group list")?;
                groups
            }
            None => Vec::new(),
        }),
        None => None,
    };
    Ok(Identity { uid, gid, groups })
}

#[cfg(target_os = "macos")]
#[test]
fn userspec_respects_group_limit() {
    let output = Command::new("/usr/bin/getconf")
        .arg("NGROUPS_MAX")
        .output()
        .unwrap();
    assert!(output.status.success());
    let limit: usize = std::str::from_utf8(&output.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let account = bu_sys::identity::user_by_uid(bu_sys::user_ids().0).unwrap();
    let spec = account.name.as_bytes();
    let groups = account.group_list().unwrap();
    let automatic = resolve(spec, None).unwrap().groups.unwrap();
    assert_eq!(automatic, &groups[..groups.len().min(limit)]);

    let explicit = (0..=limit)
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let requested = resolve(spec, Some(explicit.as_bytes()))
        .unwrap()
        .groups
        .unwrap();
    assert_eq!(requested.len(), limit + 1);
}

fn run(argv: impl Iterator<Item = std::ffi::OsString>) -> io::Result<()> {
    let args: Vec<_> = argv.skip(1).collect();
    const HELP:&str="[--userspec=USER[:GROUP]] [--groups=G1,G2,...] [--skip-chdir] ROOT [COMMAND [ARG]...]\nRun under ROOT with the selected identity, defaulting to an interactive shell. Keep the current directory only when ROOT is /.";
    let p = options(
        "chroot",
        env!("CARGO_PKG_VERSION"),
        &args,
        [
            Spec::new("userspec", None, Required),
            Spec::new("groups", None, Required),
            Spec::new("skip-chdir", None, Flag),
        ],
        HELP,
    );
    let Some((root, words)) = p.operands.split_first() else {
        usage("chroot", "missing operand")
    };
    let (mut spec, mut list, mut skip) = (&b""[..], None, false);
    for o in p.options {
        match o.name {
            "userspec" => spec = o.value.unwrap().as_bytes(),
            "groups" => list = Some(o.value.unwrap().as_bytes()),
            _ => skip = true,
        }
    }
    if skip && fs::canonicalize(root).as_deref().ok() != Some(Path::new("/")) {
        usage(
            "chroot",
            "option --skip-chdir only permitted if NEWROOT is old '/'",
        )
    }
    let before = resolve(spec, list);
    if let Err(e) = process::chroot(&CString::new(root.as_bytes())?) {
        let msg = format!(
            "cannot change root directory to {}: {}",
            bu_quote::diagnostic(root),
            file_error(&e)
        );
        fail("chroot", msg, 125)
    }
    if !skip {
        std::env::set_current_dir("/")?;
    }
    let identity = resolve(spec, list).or(before).unwrap_or_else(|msg| {
        // Older specifications have a dot between the names.
        let dot = spec.iter().position(|&c| c == b'.');
        if let (Some(dot), false) = (dot, spec.contains(&b':')) {
            let spec = [&spec[..dot], b":", &spec[dot + 1..]].concat();
            if let Ok(identity) = resolve(&spec, list) {
                bu_sys::eprintln!("chroot: warning: '.' should be ':'");
                return identity;
            }
        }
        fail("chroot", msg, 125)
    });
    if let Some(gid) = identity.gid {
        process::setgid(gid)?;
    }
    if let Some(groups) = identity.groups {
        process::setgroups(&groups)?;
    }
    if let Some(uid) = identity.uid {
        process::setuid(uid)?;
    }
    let cmd = if words.is_empty() {
        let mut c = Command::new(std::env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into()));
        c.arg("-i");
        c
    } else {
        command("chroot", words)
    };
    exec("chroot", cmd)
}
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> std::process::ExitCode {
    bu_sys::restore_sigpipe();
    run(argv).unwrap_or_else(|e| fail("chroot", file_error(&e), 125));
    std::process::ExitCode::SUCCESS
}
