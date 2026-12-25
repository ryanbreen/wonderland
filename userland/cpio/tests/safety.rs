//! What cpio leaves alone. GNU cpio 2.15 loses data in each of these, as black-box
//! runs of it show, so the safe result is stated here instead of captured.
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::{fs, os::unix::fs::symlink};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cpio-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn cpio(dir: &Path, args: &[&str], input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_cpio"))
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

/// A newc archive in which every member is a name of one file. As the format has it,
/// only the last carries the data.
fn linked(names: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut member = |name: &str, mode, nlink, data: &[u8]| {
        let fields = [7, mode, 0, 0, nlink, 1000, data.len(), 0, 0, 0, 0];
        out.extend(b"070701");
        for v in fields.into_iter().chain([name.len() + 1, 0]) {
            out.extend(format!("{v:08X}").bytes());
        }
        out.extend(name.bytes().chain([0]));
        out.resize(out.len().next_multiple_of(4), 0);
        out.extend(data);
        out.resize(out.len().next_multiple_of(4), 0);
    };
    for (n, name) in names.iter().enumerate() {
        let last = n + 1 == names.len();
        let data: &[u8] = if last { b"data\n" } else { b"" };
        member(name, 0o100644, names.len(), data);
    }
    member("TRAILER!!!", 0, 1, b"");
    out.resize(out.len().next_multiple_of(512), 0);
    out
}

#[test]
fn a_file_is_not_copied_onto_itself() {
    let dir = scratch("onto-itself");
    fs::write(dir.join("file"), "text\n").unwrap();
    fs::hard_link(dir.join("file"), dir.join("other")).unwrap();
    symlink("file", dir.join("link")).unwrap();
    symlink(".", dir.join("here")).unwrap();
    for flags in ["-plu", "-pu", "-pdu"] {
        for target in [".", "here"] {
            for name in ["file", "other", "link"] {
                let out = cpio(
                    &dir,
                    &[flags, "--quiet", target],
                    format!("{name}\n").as_bytes(),
                );
                let text = format!("cpio: {name}: source and destination are the same file\n");
                assert_eq!(
                    String::from_utf8_lossy(&out.stderr),
                    text,
                    "{flags} {target}"
                );
                assert_eq!(out.status.code(), Some(2));
            }
        }
    }
    for name in ["file", "other"] {
        assert_eq!(fs::read(dir.join(name)).unwrap(), b"text\n");
    }
    assert_eq!(fs::read_link(dir.join("link")).unwrap(), Path::new("file"));

    // Another name of the file is no obstacle, and -l finds its work done.
    fs::create_dir(dir.join("copy")).unwrap();
    for flags in ["-plu", "-plu", "-pu"] {
        let out = cpio(&dir, &[flags, "--quiet", "copy"], b"file\n");
        assert!(out.status.success(), "{out:?}");
        assert_eq!(fs::read(dir.join("copy/file")).unwrap(), b"text\n");
    }
}

#[test]
fn copy_pass_stays_below_its_directory() {
    let dir = scratch("pass-link");
    for name in ["sub", "backup", "outside"] {
        fs::create_dir(dir.join(name)).unwrap();
    }
    fs::write(dir.join("sub/file"), "new\n").unwrap();
    fs::write(dir.join("outside/file"), "old\n").unwrap();
    symlink("../outside", dir.join("backup/sub")).unwrap();
    for flags in ["-pdu", "-pu", "-pdlu"] {
        let out = cpio(&dir, &[flags, "backup"], b"sub\nsub/file\n");
        assert_eq!(out.status.code(), Some(2), "{flags} {out:?}");
        assert_eq!(fs::read(dir.join("outside/file")).unwrap(), b"old\n");
    }
    let follow = ["-pdu", "--absolute-filenames", "--quiet", "backup"];
    let out = cpio(&dir, &follow, b"sub/file\n");
    assert!(out.status.success(), "{out:?}");
    assert_eq!(fs::read(dir.join("outside/file")).unwrap(), b"new\n");
}

/// A limit on the size of files stands for the full disk.
#[test]
fn a_full_disk_does_not_open_a_private_folder() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("full-disk");
    fs::create_dir_all(dir.join("from/private")).unwrap();
    fs::create_dir(dir.join("to")).unwrap();
    fs::write(dir.join("from/private/file"), "secret\n").unwrap();
    symlink("file", dir.join("from/private/link")).unwrap();
    fs::write(dir.join("from/large"), [1; 100_000]).unwrap();
    let private = |name| dir.join(name).join("private");
    fs::set_permissions(private("from"), fs::Permissions::from_mode(0o700)).unwrap();
    let mut child = Command::new("/bin/sh")
        .args(["-c", "trap '' XFSZ; ulimit -f 8; exec \"$0\" -pdm --quiet ../to"])
        .arg(env!("CARGO_BIN_EXE_cpio"))
        .current_dir(dir.join("from"))
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let names = b"private\nprivate/file\nprivate/link\nlarge\n";
    child.stdin.take().unwrap().write_all(names).unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("write error: "));
    let mode = fs::metadata(private("to")).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    assert_eq!(fs::read(private("to").join("link")).unwrap(), b"secret\n");
}

#[test]
fn append_keeps_what_follows_the_archive() {
    let dir = scratch("append-after");
    fs::write(dir.join("more"), "more\n").unwrap();
    let append = ["-oA", "--quiet", "-O", "a"];
    for tail in [linked(&["later"]), b"\x1f\x8bcompressed".to_vec()] {
        let whole = [linked(&["early"]), vec![0; 512], tail].concat();
        fs::write(dir.join("a"), &whole).unwrap();
        let out = cpio(&dir, &append, b"more\n");
        let text = "cpio: a: Cannot append: more data follows the end of the archive\n";
        assert_eq!(String::from_utf8_lossy(&out.stderr), text);
        assert_eq!(out.status.code(), Some(2));
        assert_eq!(fs::read(dir.join("a")).unwrap(), whole);
    }
    // Padding is no data.
    fs::write(
        dir.join("a"),
        [linked(&["early"]), vec![0; 40_000]].concat(),
    )
    .unwrap();
    assert!(cpio(&dir, &append, b"more\n").status.success());
    let out = cpio(&dir, &["-t", "--quiet", "-F", "a"], b"");
    assert_eq!(out.stdout, b"early\nmore\n");
}

/// The rename-linked case of the suite leaves the last name out at the prompt.
#[test]
fn links_get_the_data_when_its_name_stays_out() {
    let dir = scratch("link-data");
    let names = ["one", "two", "last"];
    fs::write(dir.join("last"), "newer\n").unwrap();
    let out = cpio(&dir, &["-i", "--quiet"], &linked(&names));
    assert!(out.status.success(), "{out:?}");
    assert_eq!(fs::read(dir.join("one")).unwrap(), b"data\n");
    assert_eq!(fs::read(dir.join("two")).unwrap(), b"data\n");
    assert_eq!(fs::read(dir.join("last")).unwrap(), b"newer\n");

    for last in ["../last", "absent/last"] {
        fs::remove_file(dir.join("one")).unwrap();
        let out = cpio(&dir, &["-i", "--quiet"], &linked(&["one", last]));
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        assert_eq!(fs::read(dir.join("one")).unwrap(), b"data\n");
    }
}

/// A member of a tar archive of the kind that `flag` says.
fn tar_member(name: &[u8], flag: u8, link: &[u8], data: &[u8]) -> Vec<u8> {
    let mut h = vec![0; 512];
    h[..name.len()].copy_from_slice(name);
    h[157..157 + link.len()].copy_from_slice(link);
    h[156] = flag;
    let size = format!("{:011o}", data.len());
    for (at, text) in [
        (100, "0000644"),
        (108, "0000000"),
        (116, "0000000"),
        (124, &size),
    ] {
        h[at..at + text.len()].copy_from_slice(text.as_bytes());
    }
    h[148..156].fill(b' ');
    let sum: u32 = h.iter().map(|&b| u32::from(b)).sum();
    h[148..156].copy_from_slice(format!("{sum:07o}\0").as_bytes());
    h.extend(data);
    h.resize(h.len().next_multiple_of(512), 0);
    h
}

#[test]
fn tar_members_keep_their_names_and_data() {
    let dir = scratch("tar-members");
    let long = "n".repeat(120);
    // GNU tar has the whole name in a member of its own. GNU cpio cuts it, and makes a
    // file of that member.
    let archive = [
        tar_member(b"././@LongLink", b'L', b"", format!("{long}\0").as_bytes()),
        tar_member(&long.as_bytes()[..100], b'0', b"", b"data\n"),
        // The file of this link is not in the archive. GNU cpio ends with status 0.
        tar_member(b"lost", b'1', b"absent", b""),
        vec![0; 1024],
    ];
    let out = cpio(&dir, &["-i", "--quiet"], &archive.concat());
    let text = "cpio: cannot link absent to lost: No such file or directory\n";
    assert_eq!(String::from_utf8_lossy(&out.stderr), text);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(fs::read(dir.join(&long)).unwrap(), b"data\n");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);

    // The names of a file are links while the first name fits a header. GNU cpio cuts it.
    let folder = "d".repeat(90);
    fs::create_dir(dir.join(&folder)).unwrap();
    let first = format!("{folder}/a-name-of-20-letters");
    fs::write(dir.join(&first), "text\n").unwrap();
    for name in ["b", "c"] {
        fs::hard_link(dir.join(&first), dir.join(name)).unwrap();
    }
    for (names, links) in [(format!("{first}\nb\nc\n"), 1), ("b\nc\n".into(), 2)] {
        let archive = cpio(&dir, &["-o", "--quiet", "-H", "ustar"], names.as_bytes());
        assert!(archive.status.success(), "{archive:?}");
        let to = dir.join(format!("out{links}"));
        fs::create_dir(&to).unwrap();
        let out = cpio(&to, &["-id", "--quiet"], &archive.stdout);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(fs::read(to.join("c")).unwrap(), b"text\n");
        let nlink = std::os::unix::fs::MetadataExt::nlink(&fs::metadata(to.join("c")).unwrap());
        assert_eq!(nlink, links);
    }
}

#[test]
fn a_part_of_a_file_does_not_replace_it() {
    let dir = scratch("parts");
    for name in ["member", "label"] {
        fs::write(dir.join(name), "whole\n").unwrap();
    }
    // The second volume of a backup starts with its label and the rest of a file. GNU cpio
    // empties the first of these files, and leaves only that rest in the second.
    let archive = [
        tar_member(b"label", b'V', b"", b""),
        tar_member(b"member", b'M', b"", b"rest\n"),
        tar_member(b"next", b'0', b"", b"next\n"),
        vec![0; 1024],
    ]
    .concat();
    let out = cpio(&dir, &["-iu", "--quiet"], &archive);
    let text = "cpio: member: Cannot extract -- file is continued from another volume\n";
    assert_eq!(String::from_utf8_lossy(&out.stderr), text);
    assert_eq!(out.status.code(), Some(2));
    for (name, text) in [
        ("member", "whole\n"),
        ("label", "whole\n"),
        ("next", "next\n"),
    ] {
        assert_eq!(fs::read_to_string(dir.join(name)).unwrap(), text);
    }
    let out = cpio(&dir, &["-it", "--quiet"], &archive);
    assert_eq!(out.stdout, b"label\nmember\nnext\n");
    assert!(out.status.success());
}

#[test]
fn links_lose_what_the_names_of_their_members_lose() {
    let dir = scratch("link-names");
    for name in ["src", "work", "to"] {
        fs::create_dir(dir.join(name)).unwrap();
    }
    fs::write(dir.join("src/a"), "text\n").unwrap();
    fs::hard_link(dir.join("src/a"), dir.join("src/b")).unwrap();
    let args = ["-o", "--quiet", "-H", "ustar", "--no-absolute-filenames"];
    let archive = cpio(&dir.join("work"), &args, b"../src/a\n../src/b\n");
    assert!(archive.status.success(), "{archive:?}");
    // GNU cpio links src/b to ../src/a, which is another file here, or none.
    let out = cpio(&dir.join("to"), &["-id", "--quiet"], &archive.stdout);
    assert!(out.status.success(), "{out:?}");
    let inode = |name| fs::metadata(dir.join("to/src").join(name)).unwrap();
    let inode = |name| std::os::unix::fs::MetadataExt::ino(&inode(name));
    assert_eq!(inode("a"), inode("b"));
}

#[test]
fn set_id_bits_come_back() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let dir = scratch("set-id");
    let (from, into) = (dir.join("from"), dir.join("into"));
    fs::create_dir(&from).unwrap();
    fs::create_dir(&into).unwrap();
    let program = from.join("program");
    fs::write(&program, b"data").unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o4755)).unwrap();
    let made = cpio(&from, &["-o", "-H", "newc"], b"program\n");
    assert!(cpio(&into, &["-i"], &made.stdout).status.success());
    let mode = fs::metadata(into.join("program")).unwrap().mode();
    assert_eq!(mode & 0o7777, 0o4755);
    // GNU cpio leaves the bits to whoever gets the file instead of its owner.
    let owner = fs::metadata(&program).unwrap().uid();
    let head = made.stdout.windows(6).position(|w| w == b"070701").unwrap();
    let mut foreign = made.stdout.clone();
    foreign[head + 22..head + 30].copy_from_slice(format!("{:08X}", owner + 1).as_bytes());
    let out = cpio(&into, &["-iu", "--no-preserve-owner"], &foreign);
    assert!(out.status.success(), "{out:?}");
    let mode = fs::metadata(into.join("program")).unwrap().mode();
    assert_eq!(mode & 0o7777, 0o755);
    fs::remove_dir_all(&dir).unwrap();
}
