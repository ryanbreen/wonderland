//! Extended attributes and access control lists go with a copy. Suites have no
//! fixtures with either.
use bu_acl::{Acl, GROUP_OBJ, UNDEFINED, USER};
use bu_copy::{Engine, Options, Preserve, Xattr};
use bu_sys::acl;
use bu_xattr::native::{get, set};
use std::{fs, os::unix::fs::PermissionsExt, path::Path};

fn attribute(path: &Path, name: &[u8]) -> Option<Vec<u8>> {
    let mut buffer = vec![0; 100_000];
    let length = get(path, false, name, &mut buffer).ok()?;
    buffer.truncate(length);
    Some(buffer)
}

fn copy(source: &Path, dest: &Path, preserve: Preserve) {
    let options = Options {
        preserve,
        ..Options::recursive()
    };
    let _ = fs::remove_file(dest);
    Engine::new(options)
        .run(source, dest, |_| Ok(true))
        .unwrap();
}

#[test]
fn attributes_go_with_a_copy() {
    let dir = std::env::temp_dir().join(format!("bu-copy-attributes-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let [source, dest, tree, copied] = ["source", "dest", "tree", "copied"].map(|n| dir.join(n));
    fs::write(&source, "text").unwrap();
    // A file system without them, such as an old tmpfs, has nothing to test.
    if set(&source, false, b"user.test", b"1\0\xff").is_err() {
        return fs::remove_dir_all(&dir).unwrap();
    }
    // Longer than the first buffer, but within what ext4 keeps in a block.
    let long = vec![b'v'; 3000];
    set(&source, false, b"user.long", &long).unwrap();
    set(&source, false, b"user.Beagle.x", b"left out").unwrap();
    // The owner cannot write the copy when its attributes are due.
    fs::set_permissions(&source, fs::Permissions::from_mode(0o444)).unwrap();
    let xattr = Preserve {
        xattr: Xattr::Require,
        ..Preserve::default()
    };
    for preserve in [Preserve::ALL, xattr] {
        copy(&source, &dest, preserve);
        assert_eq!(attribute(&dest, b"user.test").unwrap(), b"1\0\xff");
        assert_eq!(attribute(&dest, b"user.long").unwrap(), long);
        assert_eq!(attribute(&dest, b"user.Beagle.x"), None);
        let mode = fs::metadata(&dest).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o444);
    }
    copy(&source, &dest, Preserve::BASIC);
    assert_eq!(attribute(&dest, b"user.test"), None);
    fs::create_dir(&tree).unwrap();
    set(&tree, false, b"user.tree", b"2").unwrap();
    copy(&tree, &copied, Preserve::ALL);
    assert_eq!(attribute(&copied, b"user.tree").unwrap(), b"2");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_access_control_list_is_part_of_the_mode() {
    let dir = std::env::temp_dir().join(format!("bu-copy-acl-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let [source, dest] = ["source", "dest"].map(|n| dir.join(n));
    fs::write(&source, "text").unwrap();
    let mut list = Acl::from_mode(0o640);
    list.put(USER, 1000, 7);
    list.put(bu_acl::MASK, UNDEFINED, 7);
    // macOS, FreeBSD, and some file systems keep no such lists.
    if acl::set(&source, false, true, &list.encode()).is_ok() {
        copy(&source, &dest, Preserve::BASIC);
        let value = acl::get(&dest, false, true).unwrap().unwrap();
        let copied = Acl::decode(&value).unwrap();
        assert_eq!(copied, list);
        assert_eq!(copied.get(GROUP_OBJ, UNDEFINED).unwrap().perm, 4);
        copy(&source, &dest, Preserve::default());
        assert_eq!(acl::get(&dest, false, true).unwrap(), None);
    }
    fs::remove_dir_all(&dir).unwrap();
}
