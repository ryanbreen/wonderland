//! What lsblk says depends on no file of the folder where it starts.
use std::{fs, os::unix::fs::symlink, process::Command};

#[test]
fn a_disk_without_a_device_link_has_no_bus() {
    let top = std::env::temp_dir().join(format!("lsblk-folder-{}", std::process::id()));
    let (disk, numbers, here) = (top.join("sys/block/vda"), top.join("sys/dev/block"), top.join("here"));
    for dir in [&disk, &numbers, &here.join("virtio")] {
        fs::create_dir_all(dir).unwrap();
    }
    fs::write(disk.join("dev"), "253:0\n").unwrap();
    fs::write(disk.join("size"), "2048\n").unwrap();
    symlink(&disk, numbers.join("253:0")).unwrap();
    symlink("virtio", here.join("subsystem")).unwrap();
    let mut lsblk = Command::new(env!("CARGO_BIN_EXE_lsblk"));
    let out = lsblk.args(["-nro", "NAME,TRAN", "--sysroot"]).arg(&top).current_dir(&here).output().unwrap();
    assert_eq!((String::from_utf8_lossy(&out.stdout).trim_end(), out.status.code()), ("vda", Some(0)));
    fs::remove_dir_all(&top).unwrap();
}
