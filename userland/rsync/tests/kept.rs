//! No file is lost in a copy: what the suite cannot show, since the program is interrupted, a read or a backup fails,
//! or Debian's program loses the file. reference/kept_copies.py compares the two by chance.
use std::{
    fs::{self, File, FileTimes},
    os::unix::fs::MetadataExt,
    process::Command,
    thread::sleep,
    time::Duration,
};

mod lab;
use lab::{Lab, RSYNC};

/// The arguments of a copy to "another computer", which is this one.
fn far(lab: &Lab) -> [String; 4] {
    fs::write(lab.0.join("shell"), "shift\nexec sh -c \"$*\"\n").unwrap();
    ["-e".into(), format!("sh {}/shell", lab.0.display()), format!("--rsync-path={RSYNC}"), format!("h:{}/dst/", lab.0.display())]
}
fn root() -> bool {
    fs::metadata("/proc/self").or_else(|_| fs::metadata(std::env::temp_dir())).is_ok_and(|it| it.uid() == 0)
}

#[test]
fn a_part_is_not_the_file_itself() {
    let lab = Lab::new("dot");
    lab.write("src/f", b"data", 0);
    lab.rsync(&["-a", "--partial-dir=.", "--remove-source-files", "src/", "dst/"]);
    assert_eq!(lab.read("dst/f"), "data");
}

#[test]
fn files_of_one_name_share_no_part() {
    let lab = Lab::new("shared");
    lab.write("src/a/report", b"one", 0);
    lab.write("src/b/report", b"two2", 0);
    let stage = format!("--partial-dir={}/stage", lab.0.display());
    let (_, said) = lab.rsync(&["-a", "--delay-updates", &stage, "--remove-source-files", "src/", "dst/"]);
    let kept = |name: &str| [lab.read(&format!("dst/{name}")), lab.read(&format!("src/{name}"))];
    assert!(kept("a/report").contains(&"one".into()) && kept("b/report").contains(&"two2".into()), "{said}");
    assert_ne!(lab.read("dst/a/report"), "two2");
}

/// A backup and a file that waits would have one name.
#[test]
fn folders_that_two_options_share_are_refused() {
    let lab = Lab::new("two");
    lab.write("src/f", b"new", 0);
    lab.write("dst/f", b"old", 5);
    for (partial, backup) in [(".old", ".old"), ("./.old/", ".old"), (".old/x", ".old"), (".old", "sub/.old")] {
        let (partial, backup) = (format!("--partial-dir={partial}"), format!("--backup-dir={backup}"));
        let (status, said) = lab.rsync(&["-ab", "--delay-updates", &partial, &backup, "--remove-source-files", "src/", "dst/"]);
        assert_eq!((status, &*lab.read("src/f"), &*lab.read("dst/f")), (1, "new", "old"), "{partial} {backup}: {said}");
    }
    let (status, _) = lab.rsync(&["-a", "--partial-dir=x/..", "src/", "dst/"]);
    assert_eq!((status, &*lab.read("dst/f")), (1, "old"));
}

/// The folder that has to make way stays until the file is there.
#[test]
fn a_folder_goes_only_for_a_whole_file() {
    let lab = Lab::new("whole");
    lab.write("src/f", &vec![b'n'; 8_000_000], 0);
    lab.write("dst/f/x", b"unique", 7);
    let far = far(&lab);
    let child = lab.start(&["-a", "--force", "--bwlimit=500", &far[0], &far[1], &far[2], "src/", &far[3]]);
    sleep(Duration::from_millis(1500));
    assert!(Command::new("kill").arg(child.id().to_string()).status().unwrap().success());
    lab.end(child, 5);
    assert_eq!(lab.read("dst/f/x"), "unique", "{}", lab.read("said"));
    let (status, said) = lab.rsync(&["-a", "--force", "src/", "dst/"]);
    assert_eq!((status, fs::metadata(lab.0.join("dst/f")).unwrap().len()), (0, 8_000_000), "{said}");
}

/// Each backup of what is deleted lands in a folder that is deleted next.
#[test]
fn backups_of_backups_come_to_an_end() {
    let lab = Lab::new("twice");
    lab.write("src/d/f", b"new", 0);
    lab.write("dst/d/.old/e/x", b"unique", 5);
    lab.write("dst/d/.old/d/.old/y", b"older", 6);
    let child = lab.start(&["-ab", "--delete", "--backup-dir=d/.old", "src/", "dst/"]);
    lab.end(child, 10);
    assert_eq!([lab.read("dst/d/.old/d/.old/e/x"), lab.read("dst/d/.old/d/.old/y")], ["unique", "older"], "{}", lab.read("said"));
}

/// A new backup that is made a second time shares its files with the older one, which stays as it was.
#[test]
fn an_older_backup_does_not_change_with_a_newer_one() {
    let lab = Lab::new("older");
    let new = |data: &[u8], mode: u32| {
        let _ = fs::remove_dir_all(lab.0.join("dst"));
        lab.write("src/f", data, if data == b"data" { 1 } else { 0 });
        lab.mode("src/f", mode);
        lab.write("prev/f", b"data", 1);
        lab.mode("prev/f", 0o644);
        fs::create_dir(lab.0.join("dst")).unwrap();
        fs::hard_link(lab.0.join("prev/f"), lab.0.join("dst/f")).unwrap();
    };
    let links = |name: &str| fs::metadata(lab.0.join(name)).map(|it| (it.mode() & 0o777, it.nlink())).unwrap();
    for option in ["--link-dest=../prev", "--copy-dest=../prev", "--compare-dest=../prev"] {
        new(b"data", 0o600);
        let (status, said) = lab.rsync(&["-ai", option, "src/", "dst/"]);
        assert_eq!((status, links("prev/f"), links("dst/f")), (0, (0o644, 1), (0o600, 1)), "{option}: {said}");
        for how in ["--inplace", "--append"] {
            new(b"data and more", 0o644);
            let (status, said) = lab.rsync(&["-a", how, option, "src/", "dst/"]);
            assert_eq!((status, &*lab.read("prev/f"), &*lab.read("dst/f")), (0, "data", "data and more"), "{how} {option}: {said}");
        }
    }
    // What does not change is still one file, and the names of one file at the source are one here.
    new(b"data", 0o644);
    assert_eq!(lab.rsync(&["-a", "--link-dest=../prev", "src/", "dst/"]).0, 0);
    assert_eq!(links("dst/f"), (0o644, 2));
    fs::hard_link(lab.0.join("src/f"), lab.0.join("src/g")).unwrap();
    lab.mode("src/f", 0o600);
    assert_eq!(lab.rsync(&["-aH", "--link-dest=../prev", "src/", "dst/"]).0, 0);
    assert_eq!((links("prev/f"), links("dst/f"), links("dst/g")), ((0o644, 1), (0o600, 2), (0o600, 2)));
    // Without such a folder a file changes under all its names, as with the original.
    new(b"data", 0o600);
    assert_eq!(lab.rsync(&["-a", "src/", "dst/"]).0, 0);
    assert_eq!(links("prev/f"), (0o600, 2));
}

#[test]
fn update_keeps_the_newer_name_of_a_linked_file() {
    let lab = Lab::new("newer");
    lab.write("src/a", b"aaaa", 5);
    fs::hard_link(lab.0.join("src/a"), lab.0.join("src/b")).unwrap();
    lab.write("dst/a", b"aaaa", 5);
    lab.write("dst/b", b"newer work", 1);
    let (_, said) = lab.rsync(&["-aHu", "src/", "dst/"]);
    assert_eq!(lab.read("dst/b"), "newer work", "{said}");
}

#[test]
fn a_backup_is_made_in_each_way() {
    for args in ["--link-dest=../prev", "--copy-dest=../prev", "--compare-dest=../prev"] {
        let lab = Lab::new("backup");
        lab.write("src/f", b"same", 5);
        lab.write("prev/f", b"same", 5);
        lab.write("dst/f", b"unique", 7);
        let (_, said) = lab.rsync(&["-ab", args, "src/", "dst/"]);
        assert_eq!(lab.read("dst/f~"), "unique", "{args}: {said}");
    }
}

#[test]
fn the_old_file_stays_when_its_backup_fails() {
    // A folder that is not empty has the name of the backup.
    for (args, new) in [(&["--inplace"][..], "src/f"), (&[], "src/f"), (&["--delay-updates"], "src/f"), (&["--force"], "src/f/x")] {
        let lab = Lab::new("failed");
        lab.write(new, b"new data", 1);
        lab.write("dst/f", b"unique", 7);
        lab.write("bk/f/x/y", b"", 0);
        let (status, said) = lab.rsync(&[&["-ab", "--backup-dir=../bk"][..], args, &["src/", "dst/"]].concat());
        assert_eq!((status, &*lab.read("dst/f")), (23, "unique"), "{args:?}: {said}");
    }
}

/// A signal ends a long file at once, and the old one is the backup of its part.
#[test]
fn a_part_takes_no_place_without_a_backup() {
    let lab = Lab::new("part");
    lab.write("src/f", &vec![b'n'; 8_000_000], 0);
    lab.write("dst/f", b"unique", 7);
    let far = far(&lab);
    let child = lab.start(&["-ab", "--partial", "--bwlimit=500", &far[0], &far[1], &far[2], "src/", &far[3]]);
    sleep(Duration::from_millis(1500));
    assert!(Command::new("kill").arg(child.id().to_string()).status().unwrap().success());
    assert_eq!(lab.end(child, 5), 20);
    // The other end keeps the part after this one has ended.
    sleep(Duration::from_secs(1));
    assert!([lab.read("dst/f"), lab.read("dst/f~")].contains(&"unique".into()), "{}", lab.read("said"));
}

#[test]
fn rules_protect_as_they_were_before_the_run() {
    let lab = Lab::new("rules");
    lab.write("dst/.rules", b"P keep\n", 0);
    lab.write("dst/sub/keep", b"x", 0);
    lab.write("src/sub/x", b"x", 0);
    lab.rsync(&["-a", "--delete-before", "-f: .rules", "src/", "dst/"]);
    assert!(lab.exists("dst/sub/keep"));
    // The names in this file end in a zero byte, and the server has to know that.
    for name in ["src/.rules", "dst/.rules"] {
        lab.write(name, b"- first\0- keep\0", 0);
    }
    lab.write("dst/keep", b"x", 0);
    lab.rsync(&["-a0", "--delete", "-f: .rules", "src/", "dst/"]);
    assert!(lab.exists("dst/keep"));
}

#[test]
fn nothing_more_is_deleted_after_a_read_error() {
    if root() {
        return;
    }
    let lab = Lab::new("queue");
    (0..1500).for_each(|n| lab.write(&format!("src/d/{n}"), b"", 0));
    lab.write("src/z/s", b"", 0);
    lab.write("dst/gone", b"x", 0);
    lab.mode("src/z", 0);
    let (status, said) = lab.rsync(&["-r", "--delete-delay", "src/", "dst/"]);
    assert_eq!((status, lab.exists("dst/gone")), (23, true), "{said}");
}

#[test]
fn a_source_that_changed_is_not_removed() {
    let lab = Lab::new("changed");
    lab.write("src/a", b"old", 0);
    lab.write("src/b", &vec![b'n'; 3_000_000], 0);
    let child = lab.start(&["-a", "--delay-updates", "--remove-source-files", "--bwlimit=1000", "src/", "dst/"]);
    while !lab.exists("dst/.~tmp~/a") {
        sleep(Duration::from_millis(5));
    }
    // The same size, and the same second.
    lab.write("src/a", b"new", 0);
    let file = File::options().write(true).open(lab.0.join("src/a")).unwrap();
    let time = file.metadata().unwrap().modified().unwrap() + Duration::from_millis(7);
    file.set_times(FileTimes::new().set_modified(time)).unwrap();
    lab.end(child, 20);
    assert_eq!((&*lab.read("src/a"), lab.exists("src/b")), ("new", false), "{}", lab.read("said"));
}

#[test]
fn an_option_that_the_server_must_know() {
    let lab = Lab::new("fifo");
    assert!(Command::new("mkfifo").arg(lab.0.join("src/f")).status().unwrap().success());
    lab.write("dst/f", b"data", 0);
    lab.rsync(&["-a", "--drop-D", "src/", "dst/"]);
    assert_eq!(lab.read("dst/f"), "data");
}

#[test]
fn append_leaves_a_file_that_is_as_long() {
    let lab = Lab::new("append");
    lab.write("src/a", b"aaaa", 1);
    fs::hard_link(lab.0.join("src/a"), lab.0.join("src/b")).unwrap();
    lab.write("dst/a", b"longer than that", 3);
    lab.write("dst/b", b"another long one", 3);
    let (_, said) = lab.rsync(&["-aH", "--append", "src/", "dst/"]);
    assert_eq!([lab.read("dst/a"), lab.read("dst/b")], ["longer than that", "another long one"], "{said}");
}

/// Each side ends when another one cannot go on.
#[test]
fn no_side_waits_for_ever() {
    let lab = Lab::new("waits");
    lab.write("src/one", b"1", 0);
    // The names come once, from a pipe that is read once.
    assert!(Command::new("mkfifo").arg(lab.0.join("names")).status().unwrap().success());
    let names = lab.0.join("names");
    std::thread::spawn(move || fs::write(names, "one\n"));
    let (status, said) = lab.rsync(&["-a", "--files-from=names", "src/", "dst/"]);
    assert_eq!((status, &*lab.read("dst/one")), (0, "1"), "{said}");
    // A signal ends the wait for another side that says nothing, and does not get the signal.
    let child = lab.start(&["-a", "-e", "sh -c 'sleep 8'", "h:x", "dst/"]);
    std::thread::sleep(Duration::from_millis(500));
    assert!(Command::new("kill").arg(child.id().to_string()).status().unwrap().success());
    assert_eq!(lab.end(child, 5), 20, "{}", lab.read("said"));
    // The first name of a file waits for the second, whose folder cannot be made: a file is in its way, with no backup.
    let lab = Lab::new("denied");
    lab.write("src/a/x", b"x", 0);
    fs::create_dir(lab.0.join("src/b")).unwrap();
    fs::hard_link(lab.0.join("src/a/x"), lab.0.join("src/b/y")).unwrap();
    fs::create_dir(lab.0.join("dst/a")).unwrap();
    lab.write("dst/b", b"unique", 0);
    lab.write("bk/b/x", b"", 0);
    let (status, said) = lab.rsync(&["-rlHb", "--no-i-r", "--backup-dir=../bk", "src/", "dst/"]);
    assert_eq!((status, &*lab.read("dst/b")), (23, "unique"), "{said}");
}

#[test]
fn a_device_is_copied_and_written_when_that_is_asked() {
    let lab = Lab::new("device");
    let (status, said) = lab.rsync(&["--copy-devices", "/dev/null", "dst/z"]);
    assert!(status == 0 && fs::symlink_metadata(lab.0.join("dst/z")).is_ok_and(|it| it.is_file()), "{said}");
    lab.write("src/n", b"data", 0);
    let (status, said) = lab.rsync(&["--write-devices", "src/n", "/dev/null"]);
    assert_eq!(status, 0, "{said}");
}

/// Only these systems make one for a user who is not root.
/// A backup that goes by the time of the last change would take each folder again after every run.
#[test]
#[cfg(target_os = "linux")]
fn access_lists_that_are_right_are_not_set_again() {
    let lab = Lab::new("lists");
    lab.write("src/plain/f", b"x", 5);
    lab.write("src/listed/f", b"x", 5);
    let mut list = bu_acl::Acl(Vec::new());
    for (tag, id, perm) in [(bu_acl::USER_OBJ, 0, 7), (bu_acl::USER, 1, 5), (bu_acl::GROUP_OBJ, 0, 5), (bu_acl::MASK, 0, 5), (bu_acl::OTHER, 0, 0)] {
        list.0.push(bu_acl::Entry::new(tag, id, perm));
    }
    for default in [false, true] {
        // Not every file system has such lists.
        let _ = bu_sys::acl::set(&lab.0.join("src/listed"), default, false, &list.encode());
    }
    let changed = || ["plain", "listed"].map(|name| fs::metadata(lab.0.join("dst").join(name)).map(|it| (it.ctime(), it.ctime_nsec())).unwrap());
    let (status, said) = lab.rsync(&["-aA", "src/", "dst/"]);
    assert_eq!(status, 0, "{said}");
    let before = changed();
    sleep(Duration::from_millis(50));
    lab.rsync(&["-aA", "src/", "dst/"]);
    assert_eq!(changed(), before);
}

#[test]
#[cfg(any(target_os = "linux", target_os = "breenix"))]
fn a_socket_is_copied_as_one() {
    use std::os::unix::fs::FileTypeExt;
    let lab = Lab::new("socket");
    lab.write("src/f", b"data", 0);
    let _socket = std::os::unix::net::UnixListener::bind(lab.0.join("src/s")).unwrap();
    let (status, said) = lab.rsync(&["-a", "src/", "dst/"]);
    assert_eq!(status, 0, "{said}");
    assert!(fs::symlink_metadata(lab.0.join("dst/s")).unwrap().file_type().is_socket());
}

#[test]
fn a_table_of_sums_has_a_limit() {
    let lab = Lab::new("alloc");
    for name in ["src/f", "dst/f"] {
        File::create(lab.0.join(name)).unwrap().set_len(1 << 28).unwrap();
    }
    let (status, said) = lab.rsync(&["-aI", "--no-W", "-B1024", "--max-alloc=1M", "src/", "dst/"]);
    assert_eq!(status, 22, "{said}");
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;

    /// Reading this file fails. It is no end of the data, also without a checksum.
    #[test]
    fn a_read_error_is_no_end_of_a_file() {
        for sum in ["--cc=none", "--cc=md5"] {
            let lab = Lab::new("read");
            let (status, said) = lab.rsync(&[sum, "/sys/class/net/lo/speed", "dst/"]);
            assert_eq!((status, lab.exists("dst/speed")), (23, false), "{sum}: {said}");
        }
    }

    /// The sender gives such a value once, and the second file gets it from the first, in another folder.
    #[test]
    fn a_long_attribute_of_two_files_reaches_both() {
        let lab = Lab::new("long");
        let value = [b'v'; 100];
        for name in ["src/f", "src/a/f", "src/a/b/f"] {
            lab.write(name, b"data", 0);
            let set = bu_sys::xattr::path::set(&lab.0.join(name), true, b"user.long", &value);
            if set.is_err() {
                return; // This file system has none.
            }
        }
        let (status, said) = lab.rsync(&["-aX", "src", "dst/"]);
        assert_eq!(status, 0, "{said}");
        for name in ["dst/src/f", "dst/src/a/f", "dst/src/a/b/f"] {
            let mut buf = [0; 200];
            let size = bu_sys::xattr::path::get(&lab.0.join(name), true, b"user.long", &mut buf).unwrap();
            assert_eq!(buf[..size], value, "{name}");
        }
    }

    #[test]
    fn a_temporary_folder_is_on_another_file_system() {
        let lab = Lab::new("other");
        let shared = std::path::PathBuf::from(format!("/dev/shm/rsync-other-{}", std::process::id()));
        fs::create_dir(&shared).unwrap();
        lab.write("src/f", b"data", 0);
        let (status, said) = lab.rsync(&["-a", &format!("-T{}", shared.display()), "src/", "dst/"]);
        fs::remove_dir(&shared).unwrap();
        assert_eq!((status, &*lab.read("dst/f")), (0, "data"), "{said}");
    }

    /// The room that is taken ahead is no data of the next run.
    #[test]
    fn a_part_has_no_empty_end() {
        let lab = Lab::new("room");
        lab.write("src/f", &vec![b'n'; 3_000_000], 0);
        lab.write("dst/f", &vec![b'n'; 1000], 3);
        let args = ["-a", "--append-verify", "--preallocate", "src/", "dst/"];
        let mut child = lab.start(&[&["--bwlimit=500"][..], &args].concat());
        sleep(Duration::from_millis(1500));
        child.kill().unwrap();
        child.wait().unwrap();
        let part = lab.read("dst/f");
        assert!(part.len() < 3_000_000 && !part.contains('\0'), "{}", part.len());
        lab.rsync(&args);
        assert!(lab.read("dst/f") == lab.read("src/f"));
    }
}

/// The suite cannot show the script, since the path of the program stands in it. The words here are of rsync 3.5.0.
#[test]
fn a_batch_and_its_script_give_the_same_files() {
    let lab = Lab::new("batch");
    lab.write("src/f", b"new", 5);
    lab.write("src/x.sh", b"left out", 5);
    for copy in ["dst", "other"] {
        lab.write(&format!("{copy}/f"), b"old", 6);
        lab.write(&format!("{copy}/gone"), b"kept", 6);
        lab.write(&format!("{copy}/more"), b"deleted", 6);
    }
    let rules = ["--exclude=*.sh", "-f", "P gone"];
    let (status, said) = lab.rsync(&["-a", "--delete", "--only-write-batch=it's a batch", rules[0], rules[1], rules[2], "src/", "dst/"]);
    assert_eq!((status, &*lab.read("dst/f")), (0, "old"), "{said}");
    let words = r#" --filter='._-' '-a' '--delete' --read-batch='it'\''s a batch' ${1:-'dst/'} <<'#E#'"#;
    assert_eq!(lab.read("it's a batch.sh"), format!("'{RSYNC}'{words}\n- *.sh\n-r gone\n#E#\n"));
    let script = |place: &[&str]| Command::new("./it's a batch.sh").args(place).current_dir(&lab.0).status().unwrap();
    assert!(script(&[]).success() && script(&["other"]).success());
    for copy in ["dst", "other"] {
        assert_eq!(["f", "gone", "x.sh", "more"].map(|name| lab.read(&format!("{copy}/{name}"))), ["new", "kept", "-", "-"], "{copy}");
    }
}

/// --copy-as gives up root ahead of the first file, on both sides of a copy on one computer.
#[test]
fn another_user_copies() {
    if !root() {
        return;
    }
    let lab = Lab::new("as");
    lab.write("src/open", b"o", 0);
    lab.write("src/mine", b"m", 0);
    lab.mode("src/mine", 0o600);
    lab.mode("", 0o777);
    lab.mode("dst", 0o777);
    let (status, said) = lab.rsync(&["-a", "--copy-as=daemon", "src/", "dst/"]);
    assert_eq!((status, &*lab.read("dst/open"), lab.exists("dst/mine")), (23, "o", false), "{said}");
    assert_eq!(fs::metadata(lab.0.join("dst/open")).unwrap().uid(), 1);
}

/// --confine-root keeps the folders of other options, the names of a list, and the files with rules in a folder.
#[test]
fn nothing_leads_out_of_the_root() {
    let lab = Lab::new("root");
    for name in ["in/src/f", "in/src/sub/g", "out/x/f"] {
        lab.write(name, b"new", 5);
    }
    lab.write("out/secret", b"s", 5);
    lab.write("out/rules", b"- g\n", 5);
    lab.write("list", b"f\naway/secret\nlink\nsub/g\n", 5);
    std::os::unix::fs::symlink("../../out", lab.0.join("in/src/away")).unwrap();
    std::os::unix::fs::symlink("../../out/secret", lab.0.join("in/src/link")).unwrap();
    std::os::unix::fs::symlink("../../../out/rules", lab.0.join("in/src/sub/.r")).unwrap();
    let root = format!("--confine-root={}/in", lab.0.display());
    let run = |words: &[&str]| {
        let _ = fs::remove_dir_all(lab.0.join("in/dst"));
        lab.write("in/dst/f", b"old", 9);
        lab.rsync(&[&["-a", &root[..]], words, &["in/src/", "in/dst/"]].concat())
    };
    let (status, said) = run(&["-b", "--backup-dir=../../out/back"]);
    assert_eq!((status, &*lab.read("in/dst/f"), lab.exists("out/back")), (23, "old", false), "{said}");
    let (status, said) = run(&["-b", "--backup-dir=../back"]);
    assert_eq!((status, &*lab.read("in/dst/f"), &*lab.read("in/back/f")), (0, "new", "old"), "{said}");
    let (status, said) = run(&["--temp-dir=../../out"]);
    assert_eq!((status, &*lab.read("in/dst/f")), (23, "old"), "{said}");
    let (_, said) = run(&["--link-dest=../../out/x"]);
    assert_eq!(fs::metadata(lab.0.join("in/dst/f")).unwrap().nlink(), 1, "{said}");
    let (status, said) = run(&["--files-from=list", "-L"]);
    let there = ["f", "sub/g", "link", "away/secret"].map(|name| lab.read(&format!("in/dst/{name}")));
    assert_eq!((status, there), (23, ["new", "new", "-", "-"].map(String::from)), "{said}");
    let (status, said) = run(&["--filter=dir-merge .r"]);
    assert_eq!((status, lab.exists("in/dst/sub/g")), (23, false), "{said}");
    assert_eq!(run(&["--insecure-links"]).0, 1);
    // A link on the way of a name leads to a folder of the root, and what is in that one leads out.
    lab.write("list", b"near/f\nnear/away/secret\n", 5);
    std::os::unix::fs::symlink("../src", lab.0.join("in/src/near")).unwrap();
    for links in ["-L", "-k"] {
        let (status, said) = run(&["--files-from=list", links]);
        let there = ["near/f", "near/away/secret"].map(|name| lab.read(&format!("in/dst/{name}")));
        assert_eq!((status, there), (23, ["new", "-"].map(String::from)), "{links}: {said}");
    }
    // The source itself can be anywhere, with a link on its way.
    std::os::unix::fs::symlink("x", lab.0.join("out/to")).unwrap();
    let (status, said) = lab.rsync(&["-aR", &root, "out/./to/f", "in/dst/"]);
    assert_eq!((status, &*lab.read("in/dst/to/f")), (0, "new"), "{said}");
}

/// A name of a list leads through links of anybody, as long as they stay in the folder of --confine-root. Each name that
/// is refused is an error of the run.
#[test]
fn links_of_others_lead_to_what_is_in_the_root() {
    let lab = Lab::new("others");
    lab.write("in/src/sub/g", b"new", 5);
    lab.write("out/secret", b"s", 5);
    for (name, target) in [("near", "sub"), ("away", "../../out"), ("ring", "ring"), ("none", "gone")] {
        std::os::unix::fs::symlink(target, lab.0.join("in/src").join(name)).unwrap();
    }
    if root() {
        std::os::unix::fs::lchown(lab.0.join("in/src/near"), Some(1), None).unwrap();
    }
    let root = format!("--confine-root={}/in", lab.0.display());
    for (links, name, status, copied) in [
        ("-L", "near", 0, "near/g"), ("-k", "near", 0, "near/g"), ("-L", "near/g", 0, "near/g"), ("-k", "near/g", 0, "near/g"),
        ("-L", "away", 23, ""), ("-k", "away", 23, ""), ("-k", "ring", 0, "ring"), ("-k", "none", 0, "none"),
    ] {
        fs::remove_dir_all(lab.0.join("dst")).unwrap();
        lab.write("list", name.as_bytes(), 5);
        let (found, said) = lab.rsync(&["-ar", "--files-from=list", links, &root, "in/src/", "dst/"]);
        assert_eq!((found, lab.exists(&format!("dst/{name}"))), (status, status == 0), "{links} {name}: {said}");
        assert!(lab.exists(&format!("dst/{copied}")), "{links} {name}: {said}");
    }
}

/// A file with rules in the tree, and what a rule there names, is a file in the folder of --confine-root, and no pipe,
/// and has an end.
#[test]
fn rules_of_a_tree_come_from_the_root() {
    let lab = Lab::new("rules-root");
    for name in ["in/src/f", "in/src/sub/g", "in/src/sub/h"] {
        lab.write(name, b"new", 5);
    }
    lab.write("out/rules", b"- g\n", 5);
    lab.write("in/rules", b"- g\n", 5);
    let root = format!("--confine-root={}/in", lab.0.display());
    let run = || {
        let _ = fs::remove_dir_all(lab.0.join("in/dst"));
        let (status, said) = lab.rsync(&["-a", "--filter=dir-merge .r", &root, "in/src/", "in/dst/"]);
        (status, ["g", "h"].map(|name| lab.exists(&format!("in/dst/sub/{name}"))), said)
    };
    let out = format!(". {}/out/rules\n", lab.0.display());
    let large = [&b"- g\n"[..], &vec![b'#'; 1 << 22]].concat();
    for (rules, status, there) in [
        (&b". ../../../out/rules\n"[..], 11, [false; 2]),
        (out.as_bytes(), 11, [false; 2]),
        (b". /dev/zero\n", 11, [false; 2]),
        (b". ../sub/.r\n", 11, [false; 2]),
        (b". ../../rules\n", 0, [false, true]),
        (&large, 23, [false; 2]),
    ] {
        lab.write("in/src/sub/.r", rules, 5);
        let found = run();
        assert_eq!((found.0, found.1), (status, there), "{}", found.2);
    }
    // Nobody writes to this one.
    fs::remove_file(lab.0.join("in/src/sub/.r")).unwrap();
    assert!(Command::new("mkfifo").arg(lab.0.join("in/src/sub/.r")).status().unwrap().success());
    let found = run();
    assert_eq!((found.0, found.1), (23, [false; 2]), "{}", found.2);
}

/// --delete leaves the folder of --confine-root, also an empty one, because the backups go there.
#[test]
fn the_root_is_not_deleted() {
    let lab = Lab::new("root-stays");
    let root = format!("--confine-root={}/dst/up/d", lab.0.display());
    // What is deleted at the end takes the new backups along, which are backed up themselves. That is so without a root too.
    let old = "up/d/old";
    for (when, kept) in [("before", old), ("during", old), ("delay", "up/d/old/up/d/old"), ("after", "up/d/old/up/d/old")] {
        for name in ["src/a", "src/z"] {
            lab.write(name, b"new", 0);
        }
        for name in ["dst/a", "dst/z"] {
            lab.write(name, b"old", 5);
        }
        fs::create_dir_all(lab.0.join("dst/up/d")).unwrap();
        let (status, said) = lab.rsync(&["-ab", &format!("--delete-{when}"), "--backup-dir=up/d/old", &root, "src/", "dst/"]);
        let there = ["a", "z", &format!("{kept}/a"), &format!("{kept}/z")].map(|name| lab.read(&format!("dst/{name}")));
        assert_eq!((status, there), (0, ["new", "new", "old", "old"].map(String::from)), "{when}: {said}");
        fs::remove_dir_all(lab.0.join("dst/up")).unwrap();
    }
    // A file does not come in its place either.
    fs::create_dir_all(lab.0.join("dst/up/d")).unwrap();
    lab.write("src/up", b"file", 0);
    let (status, said) = lab.rsync(&["-a", "--delete", &root, "src/", "dst/"]);
    assert_eq!((status, lab.exists("dst/up/d")), (23, true), "{said}");
}

/// What a copy does in the root is the same with --confine-root, also where its own folders are in the destination, and
/// where the root is below that.
#[test]
fn the_root_changes_no_copy_in_it() {
    let lab = Lab::new("same");
    let all = || {
        let list = Command::new("find").args(["dst", "-type", "f", "-exec", "grep", "-H", "", "{}", "+"]).current_dir(&lab.0).output().unwrap();
        let mut lines: Vec<String> = String::from_utf8(list.stdout).unwrap().lines().map(String::from).collect();
        lines.sort();
        lines
    };
    let stage = format!("--partial-dir={}/dst/old/stage", lab.0.display());
    for (words, below) in [
        (&["--backup-dir=old/b", "--temp-dir=old/tmp"][..], "/dst/old"),
        (&["--backup-dir=old/b", "--delay-updates", &stage, "--delete"], "/dst/old"),
        (&["--backup-dir=d/old", "--delete", "--force"], "/dst/d"),
    ] {
        let mut found = Vec::new();
        for root in [None, Some(""), Some(below)] {
            for dir in ["src", "dst"] {
                fs::remove_dir_all(lab.0.join(dir)).unwrap();
            }
            for name in ["src/f", "src/d/e/g", "src/was/x"] {
                lab.write(name, b"new", 0);
            }
            for name in ["dst/f", "dst/d/e/g", "dst/gone/h", "dst/was", "dst/old/keep", "dst/old/tmp/keep", "dst/old/stage/keep"] {
                lab.write(name, name.as_bytes(), 5);
            }
            let root: Vec<String> = root.iter().map(|root| format!("--confine-root={}{root}", lab.0.display())).collect();
            let root: Vec<&str> = root.iter().map(|root| &root[..]).collect();
            let (status, said) = lab.rsync(&[&["-ab"], words, &root, &["src/", "dst/"]].concat());
            assert_eq!(status, 0, "{words:?} {root:?}: {said}");
            found.push(all());
        }
        assert!(found[0] == found[1] && found[0] == found[2], "{words:?}: {found:#?}");
    }
}
