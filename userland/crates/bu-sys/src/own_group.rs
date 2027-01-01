//! Files that only their owner can change, where each account has a group of its own.
//!
//! A group may write to a file only when it is sure that its owner is alone in the group: the
//! files have all accounts of the system and name nobody else, no password lets others join the
//! group, and no access list names more. Every doubt counts as somebody else.
use std::{fs, os::unix::fs::MetadataExt, path::Path};

/// How a file is reached, to ask for its access list.
// The other systems never ask.
#[cfg_attr(not(any(target_os = "linux", target_os = "breenix")), allow(dead_code))]
enum At<'a> {
    Path(&'a Path),
    File(&'a fs::File),
}

/// Whether nobody but the owner can change a file, or a group that is the owner's alone. `status`
/// is that of the file, and a link at the end of the path is followed.
pub fn tight(path: &Path, status: &fs::Metadata) -> bool {
    only_owner(&At::Path(path), status)
}
/// `tight` for an open file.
pub fn tight_open(file: &fs::File, status: &fs::Metadata) -> bool {
    only_owner(&At::File(file), status)
}
fn only_owner(at: &At, status: &fs::Metadata) -> bool {
    match status.mode() & 0o22 {
        0 => true,
        // With an access list, this bit is the limit for everybody that the list names, acl(5).
        0o20 => status.gid() == status.uid() && known::is_alone(status.uid()) && known::is_plain(at),
        _ => false,
    }
}

/// The other systems have accounts elsewhere, and access lists of other kinds.
#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
mod known {
    pub(super) fn is_alone(_: u32) -> bool {
        false
    }
    pub(super) fn is_plain(_: &super::At) -> bool {
        false
    }
}

#[cfg(any(target_os = "linux", target_os = "breenix"))]
mod known {
    use super::At;
    use crate::accounts::{switch::services, Group, User};
    use std::{fs, io, os::fd::AsFd};

    /// errno(3) of Linux, whose numbers Breenix has.
    const ENOTSUP: i32 = 95;

    /// Whether an account is the only one in the group of the same number, on this system.
    pub(super) fn is_alone(id: u32) -> bool {
        let read = |file| fs::read(file).ok();
        let (Some(switch), Some(groups), Some(users)) =
            (read("/etc/nsswitch.conf"), read("/etc/group"), read("/etc/passwd"))
        else {
            return false;
        };
        let secrets = match fs::read("/etc/gshadow") {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            // Only root can read it, and ssh and vi run as their user.
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied && crate::user_ids().1 != 0 => Vec::new(),
            Err(_) => return false,
            Ok(text) => text,
        };
        alone(&switch, [&groups, &secrets], &users, id, systemd_joins)
    }

    /// `is_alone` by the text of the files, with gshadow(5) after group(5). `joins` says whether
    /// the source `systemd` puts somebody else into the group of an account.
    fn alone(
        switch: &[u8], [groups, secrets]: [&[u8]; 2], users: &[u8], id: u32, joins: impl Fn(&Group, &User) -> bool,
    ) -> bool {
        // A login gets the groups of a line that `#` turns into a comment too.
        let (Some(all), Some(users)) = (entries(groups, Group::parse), entries(users, User::parse)) else {
            return false;
        };
        let comments = groups.split(|&b| b == b'\n').map(<[u8]>::trim_ascii_start);
        let comments = comments.filter_map(|line| Group::parse(line.strip_prefix(b"#")?));
        let mut own = users.iter().filter(|user| user.uid == id || user.gid == id);
        let (Some(owner), None) = (own.next(), own.next()) else { return false };
        let named = users.iter().filter(|user| user.name == owner.name).count();
        let mut same = all.iter().filter(|group| group.gid == id);
        let (Some(group), None) = (same.next(), same.next()) else { return false };
        (owner.uid, owner.gid, named) == (id, id, 1)
            && group.members.iter().all(|member| *member == owner.name)
            && !comments.into_iter().any(|group| group.gid == id)
            && !is_open(groups, secrets, group, &owner.name)
            && match beside(switch) {
                Some(asks) => !asks || !joins(group, owner),
                None => false,
            }
    }
    /// Whether somebody else can join a group with newgrp(1): by its password, or as one that
    /// gshadow(5) names.
    fn is_open(groups: &[u8], secrets: &[u8], group: &Group, owner: &[u8]) -> bool {
        // With no password only the members can, and these marks begin none. The x of /etc/group
        // stands for the other file.
        let is_usable = |word: &[u8]| !matches!(word, b"" | b"x" | [b'!' | b'*', ..]);
        let lines = |text| <[u8]>::split(text, |&b| b == b'\n').map(<[u8]>::trim_ascii_start);
        let password = |line: &[u8]| line.split(|&b| b == b':').nth(1).is_some_and(is_usable);
        lines(groups).any(|line| Group::parse(line).is_some_and(|own| own.gid == group.gid) && password(line))
            || lines(secrets).any(|line| {
                let is_own = line.strip_prefix(&group.name[..]).is_some_and(|rest| rest.starts_with(b":"));
                let names = line.split(|&b| b == b':').skip(2).flat_map(|names| names.split(|&b| b == b','));
                let mut names = names.map(<[u8]>::trim_ascii).filter(|name| !name.is_empty());
                line.starts_with(b"+") || is_own && (password(line) || names.any(|name| name != owner))
            })
    }
    /// Every entry of a file, or None if a line makes no sense. That can be one of NIS.
    fn entries<T>(text: &[u8], parse: impl Fn(&[u8]) -> Option<T>) -> Option<Vec<T>> {
        let lines = text.split(|&b| b == b'\n').map(<[u8]>::trim_ascii_start);
        let lines = lines.filter(|line| !line.is_empty() && !line.starts_with(b"#"));
        lines.map(|line| parse(line).filter(|_| !matches!(line[0], b'+' | b'-'))).collect()
    }
    /// Whether nsswitch.conf(5) names `systemd` beside the files, or None if it names another
    /// source or does not say. `compat` has no more than the files, whose lines have no plus here.
    fn beside(switch: &[u8]) -> Option<bool> {
        let (mut asks, mut seen) = (false, [false; 2]);
        for line in switch.split(|&b| b == b'\n') {
            for (at, database) in ["passwd", "group", "initgroups", "gshadow"].into_iter().enumerate() {
                // Without a line of its own, initgroups goes by that of group, and gshadow by files.
                let sources = services(line, database.as_bytes(), &["-"]);
                if sources.first().is_some_and(|source| source.name == "-") {
                    continue;
                }
                if sources.is_empty() {
                    return None;
                }
                if let Some(seen) = seen.get_mut(at) {
                    *seen = true;
                }
                for source in sources {
                    match &source.name[..] {
                        "files" | "compat" => {}
                        "systemd" => asks = true,
                        _ => return None,
                    }
                }
            }
        }
        (seen == [true; 2]).then_some(asks)
    }
    /// Nothing answers for `systemd` on Breenix, so it has no accounts there.
    fn systemd_joins(group: &Group, owner: &User) -> bool {
        #[cfg(target_os = "linux")]
        return crate::accounts::sources::systemd_joins(group, owner).unwrap_or(true);
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (group, owner);
            false
        }
    }

    /// Whether a file has no access list with more than its owner, its group, and all others.
    pub(super) fn is_plain(at: &At) -> bool {
        let list = match at {
            At::Path(path) => crate::acl::get(path, false, true),
            At::File(file) => crate::acl::get_open(file, false),
        };
        match list {
            Ok(None) => true,
            Ok(Some(list)) => is_basic(&list),
            // The filesystem has no such lists, and may have others.
            Err(e) if e.raw_os_error() == Some(ENOTSUP) => {
                let status = match at {
                    At::Path(path) => crate::statfs(path),
                    At::File(file) => crate::fstatfs(file.as_fd()),
                };
                status.is_ok_and(|status| LOCAL.contains(&(status.f_type as u32)))
            }
            Err(_) => false,
        }
    }
    /// The filesystems of statfs(2) that keep no other access lists: ext2 to ext4, tmpfs, ramfs,
    /// XFS, Btrfs, F2FS, and overlayfs.
    const LOCAL: [u32; 7] =
        [0xef53, 0x0102_1994, 0x8584_58f6, 0x5846_5342, 0x9123_683e, 0xf2f5_2010, 0x794c_7630];

    /// Whether a list has only the three entries that are the mode. The layout is that of `acl`.
    fn is_basic(list: &[u8]) -> bool {
        const OWNER: u16 = 1;
        const GROUP: u16 = 4;
        const OTHERS: u16 = 0x20;
        let Some((version, entries)) = list.split_first_chunk() else { return false };
        let tags = entries.chunks(8).map(|entry| entry.first_chunk().map(|tag| u16::from_le_bytes(*tag)));
        u32::from_le_bytes(*version) == 2 && entries.len() == 24 && tags.eq([OWNER, GROUP, OTHERS].map(Some))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        const SWITCH: &str = "passwd: files\ngroup: files\nshadow: files ldap\n";
        const GROUPS: &str = "root:x:0:\nuna:x:1000:\nall:x:100:ben,una\n";
        const USERS: &str = "root:x:0:0::/root:/bin/sh\nuna:x:1000:1000::/home/una:/bin/sh\n";

        fn told(switch: &str, groups: &str, users: &str, joins: bool) -> bool {
            alone(switch.as_bytes(), [groups.as_bytes(), b""], users.as_bytes(), 1000, |_, _| joins)
        }

        #[test]
        fn a_group_is_the_owners_alone_only_without_any_other_account() {
            assert!(told(SWITCH, GROUPS, USERS, true));
            for (groups, users, want) in [
                ("una:x:1000:una\n", "", true),
                ("una:x:1000:una,ben\n", "", false),
                // Another name of the same group.
                ("una:x:1000:\nmore:x:1000:\n", "", false),
                ("una:x:1000:\n#more:x:1000:ben\n", "", false),
                ("una:x:1000:\n# People\n\n", "", true),
                // No list names an account whose own group it is.
                (GROUPS, "ben:x:1001:1000:::\n", false),
                (GROUPS, "ben:x:1001:1001:::\n", true),
                // Another name of the same account, and another account of the same name.
                (GROUPS, "ben:x:1000:1001:::\n", false),
                (GROUPS, "una:x:1001:1001:::\n", false),
                // Lines that somebody else may read in another way.
                (GROUPS, "ben:x:1001: 1000:::\n", false),
                (GROUPS, "+::::::\n", false),
                (GROUPS, "+ben:x:1001:1001:::\n", false),
                ("una:x:1000:\n+\n", "", false),
                ("una:x:1000:\nmore:x\n", "", false),
                ("all:x:100:una\n", "", false),
            ] {
                let users = USERS.to_owned() + users;
                assert_eq!(told(SWITCH, groups, &users, true), want, "{groups} {users}");
            }
            // The group is not the account's own.
            assert!(!told(SWITCH, GROUPS, "una:x:1000:100:::\n", false));
            assert!(!told(SWITCH, GROUPS, "ben:x:1001:1000:::\n", false));
        }

        #[test]
        fn a_group_that_others_can_join_is_not_the_owners_alone() {
            const HASH: &str = "$6$salt$hash";
            let told = |group: &str, secrets: &str| {
                let groups = format!("una:{group}:1000:\n");
                alone(SWITCH.as_bytes(), [groups.as_bytes(), secrets.as_bytes()], USERS.as_bytes(), 1000, |_, _| false)
            };
            for (group, secrets, want) in [
                ("x", "".into(), true),
                ("", "".into(), true),
                ("!", "una:!::\n".into(), true),
                ("x", "una:*::\n".into(), true),
                ("x", "una:::una\n".into(), true),
                ("x", "una:!:una:una\n".into(), true),
                ("x", format!("all:{HASH}:ben:ben\nunab:{HASH}::\nuna:!::\n"), true),
                (HASH, "".into(), false),
                (HASH, "una:!::\n".into(), false),
                ("x", format!("una:{HASH}::\n"), false),
                ("x", format!("una:!::\nuna:{HASH}::\n"), false),
                // An administrator, and a member that the other file lacks.
                ("x", "una:!:ben:\n".into(), false),
                ("x", "una:!::una,ben\n".into(), false),
                ("x", "+\n".into(), false),
            ] {
                assert_eq!(told(group, &secrets), want, "{group} {secrets}");
            }
        }

        #[test]
        fn a_source_that_may_have_more_accounts_is_a_doubt() {
            for (switch, asks) in [
                ("passwd: files\ngroup: files\ninitgroups: files\n", Some(false)),
                ("passwd: compat\ngroup: compat # sss\n", Some(false)),
                ("passwd: files systemd\ngroup: files\n", Some(true)),
                ("passwd: files\ngroup: files [SUCCESS=merge] systemd\n", Some(true)),
                ("passwd: files ldap\ngroup: files\n", None),
                ("passwd: files\ngroup: files sss\n", None),
                ("passwd: files [NOTFOUND=return] nis\ngroup: files\n", None),
                ("passwd: files\ngroup: files\ninitgroups: ldap\n", None),
                ("passwd: files\ngroup: files\ngroup: files extrausers\n", None),
                ("passwd: files\ngroup: files\ngshadow: files systemd\n", Some(true)),
                ("passwd: files\ngroup: files\ngshadow: files ldap\n", None),
                ("passwd: files\n#group: files\n", None),
                ("passwd: files\ngroup:\n", None),
                ("group: files\n", None),
                ("", None),
            ] {
                assert_eq!(beside(switch.as_bytes()), asks, "{switch}");
                for joins in [false, true] {
                    assert_eq!(told(switch, GROUPS, USERS, joins), asks == Some(false) || asks == Some(true) && !joins, "{switch}");
                }
            }
        }

        #[test]
        fn an_access_list_that_names_somebody_is_a_doubt() {
            let list = |entries: &[(u16, u16, u32)]| {
                let entries = entries.iter().flat_map(|(tag, may, id)| {
                    [&tag.to_le_bytes()[..], &may.to_le_bytes(), &id.to_le_bytes()].concat()
                });
                2u32.to_le_bytes().into_iter().chain(entries).collect::<Vec<u8>>()
            };
            const NONE: u32 = u32::MAX;
            // The owner has to get into the folder, and can then remove it.
            let plain = list(&[(1, 7, NONE), (4, 6, NONE), (0x20, 4, NONE)]);
            let user = list(&[(1, 7, NONE), (2, 6, 1001), (4, 4, NONE), (0x10, 6, NONE), (0x20, 4, NONE)]);
            let group = list(&[(1, 7, NONE), (4, 4, NONE), (8, 6, 1001), (0x10, 6, NONE), (0x20, 4, NONE)]);
            assert!(is_basic(&plain));
            for list in [&user[..], &group, b"", &plain[..27], &plain[..12]] {
                assert!(!is_basic(list), "{list:?}");
            }
            // The same with a file and with a folder, where the filesystem has such lists.
            let home = std::env::temp_dir().join(format!("bu-sys-group-{}", std::process::id()));
            fs::create_dir_all(&home).unwrap();
            let file = home.join("file");
            fs::write(&file, "").unwrap();
            for path in [&file, &home] {
                let open = fs::File::open(path).unwrap();
                assert!(is_plain(&At::Path(path)) && is_plain(&At::File(&open)));
                for (list, want) in [(&user, false), (&group, false), (&plain, true)] {
                    match crate::acl::set(path, false, true, list) {
                        Err(e) if e.raw_os_error() == Some(ENOTSUP) => continue,
                        done => done.unwrap(),
                    }
                    assert_eq!([is_plain(&At::Path(path)), is_plain(&At::File(&open))], [want; 2]);
                }
            }
            assert!(!is_plain(&At::Path(&home.join("none"))));
            fs::remove_dir_all(&home).unwrap();
        }
    }
}
