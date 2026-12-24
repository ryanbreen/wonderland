//! New directories under a default access control list. This test changes the
//! umask, so it has a process of its own.
use bu_acl::Acl;
use bu_copy::{Engine, Options};
use bu_sys::acl;
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
};

/// The bits of each directory were recorded from the reference, except for
/// "shared" in the first row. The reference makes it 0770, where the list gives
/// the group no write permission.
#[test]
fn a_new_directory_gets_no_more_than_a_default_list_allows() {
    let dir = std::env::temp_dir().join(format!("bu-copy-default-{}", std::process::id()));
    let [source, team] = ["source", "team"].map(|n| dir.join(n));
    let names = [("plain", 0o755), ("shared", 0o775), ("sticky", 0o1777)];
    for (name, mode) in names {
        fs::create_dir_all(source.join(name)).unwrap();
        fs::write(source.join(name).join("file"), "").unwrap();
        fs::set_permissions(source.join(name), fs::Permissions::from_mode(mode)).unwrap();
    }
    fs::create_dir(&team).unwrap();
    // On Linux, what is made in a set-group-ID directory is one too.
    let shared = u32::from(cfg!(target_os = "linux")) * 0o2000;
    fs::set_permissions(&team, fs::Permissions::from_mode(0o755 | shared)).unwrap();
    let group = fs::metadata(&team).unwrap().gid();
    for (umask, list, expected) in [
        (0o002, 0o750, [0o750, 0o750, 0o1750]),
        (0o022, 0o750, [0o750, 0o750, 0o1750]),
        (0o022, 0o777, [0o755, 0o755, 0o1755]),
        (0o077, 0o777, [0o755, 0o755, 0o1755]),
        (0o002, 0o777, [0o755, 0o775, 0o1775]),
        // The files still go into a directory that its owner cannot write to.
        (0o022, 0o555, [0o555, 0o555, 0o1555]),
    ] {
        // macOS, FreeBSD, and some file systems keep no such lists.
        let list = Acl::from_mode(list).encode();
        if acl::set(&team, true, true, &list).is_err() {
            break;
        }
        for parents in [false, true] {
            bu_sys::replace_umask(umask);
            let mut engine = Engine::new(Options {
                parents,
                ..Options::recursive()
            });
            for (name, _) in names {
                let name = if parents {
                    format!("{name}/file")
                } else {
                    name.into()
                };
                let copied = engine.run(&source.join(&name), &team.join(&name), |_| Ok(true));
                copied.unwrap();
            }
            let modes = names.map(|(name, _)| {
                let made = team.join(name);
                let mode = fs::metadata(&made).unwrap().permissions().mode();
                assert!(made.join("file").exists());
                assert_eq!(fs::metadata(&made).unwrap().gid(), group);
                fs::set_permissions(&made, fs::Permissions::from_mode(0o700)).unwrap();
                fs::remove_dir_all(made).unwrap();
                mode & 0o7777
            });
            assert_eq!(
                modes,
                expected.map(|mode| mode | shared),
                "{umask:o} {parents}"
            );
        }
    }
    fs::remove_dir_all(&dir).unwrap();
}
