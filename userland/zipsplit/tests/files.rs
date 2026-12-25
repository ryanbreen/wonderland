//! What zipsplit does with files that have the names of its parts. The original writes over them
//! all, also over those that lead to the archive.
use std::{
    fs,
    os::unix::fs::symlink,
    path::PathBuf,
    process::{Command, Output},
};

/// An archive of three stored entries, 1, 2, and 3, in a directory of its own.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("zipsplit-{name}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let (mut data, mut central) = (vec![], vec![]);
    for name in b"123" {
        let at = (data.len() as u32).to_le_bytes();
        // APPNOTE 4.3.7 and 4.3.12, from the version needed to the length of the extra field.
        let fields = [&[10, 0, 0, 0, 0, 0, 0, 0, 0x21, 0][..], &[0; 12], &[1, 0, 0, 0]].concat();
        data.extend([b"PK\x03\x04", &fields[..], &[*name]].concat());
        central.extend([b"PK\x01\x02\x14\x03", &fields[..], &[0; 10], &at, &[*name]].concat());
    }
    let [size, at] = [central.len(), data.len()].map(|n| (n as u32).to_le_bytes());
    data.extend(central);
    data.extend([b"PK\x05\x06\0\0\0\0\x03\0\x03\0", &size[..], &at, &[0, 0]].concat());
    fs::write(dir.join("set.zip"), data).unwrap();
    dir
}
fn split(dir: &PathBuf) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_zipsplit"));
    cmd.args(["-i", "-n", "120", "set.zip"]).current_dir(dir).output().unwrap()
}

#[test]
fn older_parts_go_together_or_not_at_all() {
    let dir = scratch("older");
    let whole = fs::read(dir.join("set.zip")).unwrap();
    let out = split(&dir);
    assert!(out.status.success(), "{out:?}");
    let part = fs::read(dir.join("set1.zip")).unwrap();
    fs::write(dir.join("set1.zip"), "older").unwrap();
    assert!(split(&dir).status.success());
    assert_eq!(fs::read(dir.join("set1.zip")).unwrap(), part);
    // The last part can't be written: a link to the archive, then a pipe, a link to it, and a
    // directory.
    let last = dir.join("set3.zip");
    let pipe = dir.join("pipe");
    assert!(Command::new("mkfifo").arg(&pipe).status().unwrap().success());
    let obstacles: [&dyn Fn(); 4] = [
        &|| symlink("set.zip", &last).unwrap(),
        &|| fs::rename(&pipe, &last).unwrap(),
        &|| {
            fs::rename(&last, &pipe).unwrap();
            symlink("pipe", &last).unwrap();
        },
        &|| fs::create_dir(&last).unwrap(),
    ];
    for (n, make) in obstacles.iter().enumerate() {
        if n != 2 {
            fs::remove_file(&last).unwrap();
        }
        make();
        for name in ["set1.zip", "zipsplit.idx"] {
            fs::write(dir.join(name), "older").unwrap();
        }
        let out = split(&dir);
        assert_eq!(out.status.code(), Some(15), "{n} {out:?}");
        for name in ["set1.zip", "zipsplit.idx"] {
            assert_eq!(fs::read(dir.join(name)).unwrap(), b"older", "{n}");
        }
        assert_eq!(fs::read(dir.join("set.zip")).unwrap(), whole);
    }
    fs::remove_dir_all(&dir).unwrap();
}
