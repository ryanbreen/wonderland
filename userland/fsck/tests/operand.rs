use std::{fs, process::Command};

// A checker of another type could write over what is there.
#[test]
fn only_a_volume_that_nothing_is_known_of_goes_to_the_checker_of_ext2() {
    let root = std::env::temp_dir().join(format!("fsck-untold-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let write = |name: &str, at: usize, bytes: &[u8]| {
        let mut image = vec![0u8; 1 << 20];
        image[at..at + bytes.len()].copy_from_slice(bytes);
        fs::write(root.join(name), image).unwrap();
    };
    write("zeros", 0, b"");
    write("nilfs2", 1030, b"44");
    // One partition, of Linux, from sector 1.
    write("disk", 450, b"\x83\0\0\0\x01\0\0\0\x08\0\0\0");
    let mut disk = fs::read(root.join("disk")).unwrap();
    disk[510..512].copy_from_slice(b"\x55\xaa");
    fs::write(root.join("disk"), disk).unwrap();
    let run = |options: &[&str], name: &str| {
        let run = Command::new(env!("CARGO_BIN_EXE_fsck"))
            .args(options)
            .arg(root.join(name))
            .env("PATH", "")
            .output()
            .unwrap();
        let text = [run.stdout, run.stderr].concat();
        (String::from_utf8(text).unwrap(), run.status.code())
    };
    for name in ["zeros", "missing", ""] {
        let (text, status) = run(&["-NT"], name);
        assert!(text.contains("fsck.ext2") && status == Some(0), "{name}: {text}");
    }
    for (options, name, says) in [
        (&["-NT"][..], "nilfs2", "fsck.nilfs2 not found"),
        (&["-NT"], "disk", "no filesystem found"),
        (&["-NT", "-t", "xfs"], "zeros", "fsck.xfs not found"),
        (&["-NT", "-t", "xfs"], "missing", "fsck.xfs not found"),
    ] {
        let (text, status) = run(options, name);
        assert!(text.contains(says) && status == Some(8), "{name}: {text}");
    }
    fs::remove_dir_all(&root).unwrap();
}

// FSTAB_FILE steers only the -A table walk. An explicit image operand takes
// its type from -t or from the probe, so an inherited environment variable
// cannot choose the checker that repairs it.
#[test]
fn fstab_file_does_not_choose_an_operand_checker() {
    let root = std::env::temp_dir().join(format!("fsck-operand-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::write(root.join("disk"), vec![0u8; 65536]).unwrap();
    fs::write(root.join("table"), "disk /some minix defaults 0 2\n").unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_fsck"))
        .args(["-TN", "disk"])
        .env("FSTAB_FILE", "table")
        .current_dir(&root)
        .output()
        .unwrap();
    fs::remove_dir_all(&root).unwrap();
    // The probe finds no filesystem in zeros, so fsck proposes no checker.
    assert_eq!(String::from_utf8_lossy(&run.stdout), "");
    assert_eq!(run.status.code(), Some(8));
}
