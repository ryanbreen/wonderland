//! Files that only their owner can change, where each account has a group of its own.
use std::{
    fs,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::Path,
};

/// Whether the owner is the one account in a group, by the files of groups and of accounts. An
/// account whose own group it is counts too, though no list names it. Without one of the files,
/// nobody knows who else is in it.
fn lonely([groups, accounts]: [&Path; 2], group: u32, owner: &[u8]) -> bool {
    let (Ok(groups), Ok(accounts)) = (fs::read(groups), fs::read(accounts)) else {
        return false;
    };
    // The names in one field of the lines that have the group in another.
    let names = |text: &[u8], at: usize, names: usize| -> Vec<Vec<u8>> {
        let lines = text.split(|b| *b == b'\n').filter_map(|line| {
            let fields: Vec<_> = line.split(|b| *b == b':').collect();
            let number: u32 = std::str::from_utf8(fields.get(at)?).ok()?.parse().ok()?;
            let names = fields.get(names).filter(|_| number == group)?;
            Some(names.split(|b| *b == b',').map(<[u8]>::to_vec))
        });
        lines.flatten().filter(|name| !name.is_empty()).collect()
    };
    let all = [names(&groups, 2, 3), names(&accounts, 3, 0)].concat();
    !all.is_empty() && all.iter().all(|name| name == owner)
}
/// Whether nobody but the owner can change a file, or a group that is the owner's alone.
pub fn tight(status: &fs::Metadata) -> bool {
    match status.mode() & 0o22 {
        0 => true,
        0o20 => {
            let files = ["/etc/group", "/etc/passwd"].map(Path::new);
            let alone = |name: &[u8]| {
                crate::shell::home_directory(name).is_some()
                    && status.gid() == status.uid()
                    && lonely(files, status.gid(), name)
            };
            let owner = crate::listed_owner(status.uid());
            owner.is_some_and(|owner| alone(owner.as_bytes()))
        }
        _ => false,
    }
}

#[test]
fn a_group_is_the_owners_alone_only_without_any_other_account() {
    let home = std::env::temp_dir().join(format!("bu-sys-group-{}", std::process::id()));
    fs::create_dir_all(&home).unwrap();
    let files = [home.join("group"), home.join("passwd")];
    let account = |name: &str, group: u32| format!("{name}:x:{group}:{group}::/:/bin/sh\n");
    let una = account("una", 1000);
    for (groups, accounts, want) in [
        ("una:x:1000:\n", una.clone(), true),
        ("una:x:1000:una\nall:x:100:ben,una\n", una.clone(), true),
        ("una:x:1000:una,ben\n", una.clone(), false),
        // Another name of the same group.
        ("una:x:1000:\nmore:x:1000:ben\n", una.clone(), false),
        // No list names an account whose own group it is.
        ("una:x:1000:\n", una.clone() + &account("ben", 1000), false),
        ("una:x:1000:\n", una.clone() + &account("ben", 1001), true),
        ("una:x:1000:\n", account("ben", 1000), false),
        ("una:x:1000:\n", String::new(), false),
    ] {
        fs::write(&files[0], groups).unwrap();
        fs::write(&files[1], &accounts).unwrap();
        let [group, passwd] = &files;
        let lone = lonely([group, passwd], 1000, b"una");
        assert_eq!(lone, want, "{groups} {accounts}");
        // Without one of the two files nobody knows.
        let none = home.join("none");
        assert!(!lonely([&none, passwd], 1000, b"una"));
        assert!(!lonely([group, &none], 1000, b"una"));
    }
    fs::remove_dir_all(&home).unwrap();
}
