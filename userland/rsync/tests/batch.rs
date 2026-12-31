//! What reading and writing a batch may never do to the files that are there, whatever the batch says and however
//! the run ends. reference/kept_copies.py and reference/hostile_copies.py look for more of it by chance.
use std::{
    fs::{self, File},
    os::unix::fs::{MetadataExt, PermissionsExt},
    process::{Command, Stdio},
    time::Duration,
};

mod lab;
use lab::{Lab, RSYNC};

fn chars(parts: &[(usize, u8)]) -> Vec<u8> {
    parts.iter().flat_map(|(n, b)| vec![*b; *n]).collect()
}
fn inode(lab: &Lab, name: &str) -> u64 {
    fs::metadata(lab.0.join(name)).unwrap().ino()
}
fn mode(lab: &Lab, name: &str) -> u32 {
    fs::metadata(lab.0.join(name)).unwrap().permissions().mode() & 0o7777
}
/// All names in the folder of the test, but for what the tests make themselves.
fn names(lab: &Lab, dir: &str) -> Vec<String> {
    let names = fs::read_dir(lab.0.join(dir)).unwrap().map(|it| it.unwrap().file_name().into_string().unwrap());
    let mut names: Vec<_> = names.filter(|name| !matches!(&name[..], "said" | "shell" | "src" | "dst" | "base")).collect();
    names.sort();
    names
}
/// Run the script of a batch, with other words behind it.
fn script(lab: &Lab, name: &str, words: &[&str]) -> i32 {
    let said = File::create(lab.0.join("said")).unwrap();
    let mut command = Command::new("sh");
    command.arg(name).args(words).current_dir(&lab.0).stdin(Stdio::null());
    lab.end(command.stdout(said.try_clone().unwrap()).stderr(said).spawn().unwrap(), 20)
}
/// Cut the batch `b` behind the first place where it has TEXT.
fn cut(lab: &Lab, text: &[u8]) {
    let batch = fs::read(lab.0.join("b")).unwrap();
    let at = batch.windows(text.len()).position(|part| part == text).unwrap() + text.len();
    fs::write(lab.0.join("b"), &batch[..at]).unwrap();
}

/// The blocks that the batch wants are not there, so it cannot give the new file.
#[test]
fn a_batch_for_another_file_leaves_this_one() {
    let lab = Lab::new("other");
    for words in [&["--inplace"][..], &["--inplace", "--backup"], &["--append-verify"], &[]] {
        let _ = fs::remove_file(lab.0.join("b"));
        let old = chars(&[(1400, b'A')]);
        lab.write("base/f", if words == ["--append-verify"] { &old[..700] } else { &old }, 6);
        lab.write("src/f", &chars(&[(700, b'A'), (701, b'D')]), 5);
        lab.write("dst/f", &chars(&[(if words == ["--append-verify"] { 700 } else { 1400 }, b'B')]), 6);
        let (before, inode_before) = (lab.read("dst/f"), inode(&lab, "dst/f"));
        lab.rsync(&[&["-a", "-B700", "--only-write-batch=b"][..], words, &["src/", "base/"]].concat());
        assert_eq!(script(&lab, "b.sh", &["dst/"]), 23, "{words:?}: {}", lab.read("said"));
        assert!(lab.read("dst/f") == before && inode(&lab, "dst/f") == inode_before, "{words:?}: the old file is changed");
        assert!(names(&lab, "dst").iter().all(|name| name == "f"), "{words:?}: {:?}", names(&lab, "dst"));
        // On the right file it does its work, and in place only if it was written so.
        let was = inode(&lab, "base/f");
        assert_eq!(script(&lab, "b.sh", &["base/"]), 0, "{words:?}: {}", lab.read("said"));
        assert_eq!(lab.read("base/f"), lab.read("src/f"), "{words:?}");
        assert_eq!(inode(&lab, "base/f") == was, !words.is_empty(), "{words:?}");
        fs::remove_dir_all(lab.0.join("base")).unwrap();
    }
}

/// What came of a file is no part of it if its old blocks were not there, and an old file that still has the blocks
/// for the whole batch does not give way to a part.
#[test]
fn a_cut_batch_leaves_the_old_file() {
    for (old, word) in [("old", "--partial"), ("old", "--inplace"), ("", "--partial"), ("", "--inplace"), ("old", "-P")] {
        let lab = Lab::new("cut");
        let start = chars(&[(700, b'A')]);
        lab.write("base/f", &start, 6);
        lab.write("src/f", &[&start[..], b"TAIL"].concat(), 5);
        let old = if old.is_empty() { &start[..] } else { old.as_bytes() };
        lab.write("dst/f", old, 6);
        lab.rsync(&["-a", "-B700", "--only-write-batch=b", "src/", "base/"]);
        cut(&lab, b"TAIL");
        let (status, said) = lab.rsync(&["-a", word, "--read-batch=b", "dst/"]);
        assert_eq!((status, lab.read("dst/f").as_bytes()), (12, old), "{word}: {said}");
        assert_eq!(names(&lab, "dst"), ["f"], "{word}");
    }
}
/// A part of a new file is kept as in any other copy.
#[test]
fn a_part_of_a_new_file_is_kept() {
    let lab = Lab::new("part");
    lab.write("src/f", b"the first part TAIL and more", 5);
    lab.rsync(&["-a", "--only-write-batch=b", "src/", "dst/"]);
    cut(&lab, b"the first part TAIL");
    lab.rsync(&["-a", "--partial", "--read-batch=b", "dst/"]);
    assert_eq!(lab.read("dst/f"), "the first part TAIL");
}

/// Nobody has asked for --inplace but the batch, and a hard link leads out of the destination.
#[test]
fn a_batch_does_not_write_through_a_hard_link() {
    let lab = Lab::new("bit");
    let start = |old: &[u8]| {
        for name in ["dst/f", "outside", "b", "b.sh"] {
            let _ = fs::remove_file(lab.0.join(name));
        }
        lab.write("outside", old, 6);
        fs::hard_link(lab.0.join("outside"), lab.0.join("dst/f")).unwrap();
    };
    for word in ["--inplace", "--append"] {
        lab.write("src/f", b"old and new", 5);
        start(b"old");
        lab.rsync(&["-a", word, "--only-write-batch=b", "src/", "dst/"]);
        let (status, said) = lab.rsync(&["-a", "--read-batch=b", "dst/"]);
        assert_eq!((status, &*lab.read("dst/f"), &*lab.read("outside")), (0, "old and new", "old"), "{word}: {said}");
        // The user asks for it.
        start(b"old");
        lab.rsync(&["-a", word, "--only-write-batch=b", "src/", "dst/"]);
        let (status, said) = lab.rsync(&["-a", word, "--read-batch=b", "dst/"]);
        assert_eq!((status, &*lab.read("dst/f"), &*lab.read("outside")), (0, "old and new", "old and new"), "{word}: {said}");
    }
}
/// Both names get their data from the same old file, which the first of them changes.
#[test]
fn names_of_one_file_are_written_in_place() {
    let lab = Lab::new("names");
    let (old, new) = (chars(&[(1400, b'A')]), chars(&[(700, b'A'), (701, b'D')]));
    lab.write("src/a", &new, 5);
    lab.write("src/b", &new, 5);
    lab.write("dst/a", &old, 6);
    fs::hard_link(lab.0.join("dst/a"), lab.0.join("dst/b")).unwrap();
    lab.rsync(&["-a", "--inplace", "-B700", "--only-write-batch=b", "src/", "dst/"]);
    assert_eq!(script(&lab, "b.sh", &[]), 0, "{}", lab.read("said"));
    assert!(lab.read("dst/a").as_bytes() == new && lab.read("dst/b").as_bytes() == new);
    assert_eq!(inode(&lab, "dst/a"), inode(&lab, "dst/b"));
}

/// The blocks are those of the file itself, and not of a backup that is there from before.
#[test]
fn an_older_backup_is_no_base_of_a_batch() {
    let lab = Lab::new("backup");
    let tail = [&chars(&[(1400, b'A')])[..], b"TAIL"].concat();
    for more in [&[][..], &["--backup-dir=../old"]] {
        lab.write("src/f", &tail, 5);
        lab.write("dst/f", &chars(&[(700, b'B')]), 6);
        lab.write("dst/f~", &chars(&[(1400, b'A')]), 6);
        lab.write("old/f", &chars(&[(1400, b'A')]), 6);
        lab.rsync(&[&["-ab", "--inplace", "-B700", "--only-write-batch=b"][..], more, &["src/", "dst/"]].concat());
        assert_eq!(script(&lab, "b.sh", &[]), 0, "{}", lab.read("said"));
        assert_eq!(lab.read("dst/f").as_bytes(), tail);
        assert_eq!(lab.read(if more.is_empty() { "dst/f~" } else { "old/f" }).as_bytes(), chars(&[(700, b'B')]));
        let _ = fs::remove_file(lab.0.join("dst/f"));
    }
}

/// An old batch of the same name may have been for all to read.
#[test]
fn only_the_user_can_read_a_new_batch() {
    let lab = Lab::new("private");
    lab.write("src/f", b"private", 5);
    for name in ["b", "b.sh"] {
        lab.write(name, b"old", 6);
        lab.mode(name, 0o644);
        fs::hard_link(lab.0.join(name), lab.0.join(format!("{name}.more"))).unwrap();
    }
    let (status, said) = lab.rsync(&["-a", "--write-batch=b", "src/", "dst/"]);
    assert_eq!((status, mode(&lab, "b"), mode(&lab, "b.sh")), (0, 0o600, 0o700), "{said}");
    assert_eq!([lab.read("b.more"), lab.read("b.sh.more")], ["old", "old"]);
}
/// The way to the batch is a link of the user, who wants the file at its end.
#[test]
fn a_batch_can_be_named_by_a_link() {
    let lab = Lab::new("link");
    lab.write("src/f", b"data", 5);
    lab.write("kept/b", b"old", 6);
    std::os::unix::fs::symlink("kept/b", lab.0.join("b")).unwrap();
    let (status, said) = lab.rsync(&["-a", "--only-write-batch=b", "src/", "dst/"]);
    assert!(status == 0 && fs::symlink_metadata(lab.0.join("b")).unwrap().is_symlink(), "{said}");
    assert_eq!((script(&lab, "b.sh", &[]), &*lab.read("dst/f"), names(&lab, "kept")), (0, "data", vec!["b".to_owned()]));
}
#[test]
fn a_run_that_fails_leaves_the_batch_of_before() {
    let lab = Lab::new("before");
    lab.write("src/f", &chars(&[(300_000, b'A')]), 5);
    let from = format!("h:{}/src/", lab.0.display());
    fs::write(lab.0.join("shell"), "shift\nexec sh -c \"$*\"\n").unwrap();
    let words = |shell: &str| ["-a".to_owned(), "--write-batch=b".into(), "-e".into(), shell.to_owned(), format!("--rsync-path={RSYNC}"), from.clone(), "dst/".into()];
    let run = |shell: &str| lab.rsync(&words(shell).iter().map(String::as_str).collect::<Vec<_>>());
    fs::write(lab.0.join("part"), "shift\nsh -c \"$*\" | dd bs=1 count=40000\n").unwrap();
    fs::write(lab.0.join("slow"), "shift\nsh -c \"$*\" | { dd bs=1 count=40000; exec sleep 20; }\n").unwrap();
    // There was none, and there is none.
    assert_eq!(run("sh part").0, 12);
    assert_eq!(names(&lab, "."), ["part", "slow"]);
    assert_eq!(run("sh shell").0, 0);
    let good = (fs::read(lab.0.join("b")).unwrap(), lab.read("b.sh"));
    lab.write("src/f", &chars(&[(400_000, b'B')]), 4);
    assert_eq!(run("sh part").0, 12);
    let child = lab.start(&words("sh slow").iter().map(String::as_str).collect::<Vec<_>>());
    std::thread::sleep(Duration::from_millis(700));
    assert!(Command::new("kill").arg(child.id().to_string()).status().unwrap().success());
    assert_eq!(lab.end(child, 5), 20);
    assert!((fs::read(lab.0.join("b")).unwrap(), lab.read("b.sh")) == good, "the older batch is gone");
    assert_eq!(names(&lab, "."), ["b", "b.sh", "part", "slow"]);
}
/// The same for a run that gives up root for a user who can change no name in the folder of the batch.
#[test]
fn a_run_as_another_user_leaves_the_batch_of_before() {
    if bu_sys::user_ids().1 != 0 {
        return;
    }
    let lab = Lab::new("before-as");
    lab.write("src/f", &chars(&[(300_000, b'A')]), 5);
    let from = format!("h:{}/src/", lab.0.display());
    fs::write(lab.0.join("shell"), "shift\nexec sh -c \"$*\"\n").unwrap();
    fs::write(lab.0.join("part"), "shift\nsh -c \"$*\" | dd bs=1 count=40000\n").unwrap();
    fs::write(lab.0.join("slow"), "shift\nsh -c \"$*\" | { dd bs=1 count=40000; exec sleep 20; }\n").unwrap();
    fs::set_permissions(&lab.0, fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(lab.0.join("dst"), fs::Permissions::from_mode(0o777)).unwrap();
    let path = format!("--rsync-path={RSYNC}");
    let words = |shell: &'static str| ["-a", "--copy-as=daemon", "--write-batch=b", "-e", shell, &path, &from, "dst/"];
    let all = || (fs::read(lab.0.join("b")).unwrap(), lab.read("b.sh"));
    assert_eq!(lab.rsync(&words("sh part")).0, 12);
    assert_eq!(names(&lab, "."), ["part", "slow"]);
    let (status, said) = lab.rsync(&words("sh shell"));
    assert_eq!((status, names(&lab, ".")), (0, ["b", "b.sh", "part", "slow"].map(String::from).to_vec()), "{said}");
    let good = all();
    assert_eq!((fs::metadata(lab.0.join("dst/f")).unwrap().uid(), fs::metadata(lab.0.join("b")).unwrap().uid()), (1, 0));
    lab.write("src/f", &chars(&[(400_000, b'B')]), 4);
    assert_eq!(lab.rsync(&words("sh part")).0, 12);
    let child = lab.start(&words("sh slow"));
    std::thread::sleep(Duration::from_millis(700));
    assert!(Command::new("kill").arg(child.id().to_string()).status().unwrap().success());
    assert_eq!(lab.end(child, 5), 20);
    assert!(all() == good, "the older batch is gone");
    assert_eq!(names(&lab, "."), ["b", "b.sh", "part", "slow"]);
    // A whole one takes its place, also in a copy on one computer.
    let (status, said) = lab.rsync(&["-a", "--copy-as=daemon", "--write-batch=b", "src/", "dst/"]);
    assert_eq!(status, 0, "{said}");
    assert!(all().0 != good.0 && names(&lab, ".") == ["b", "b.sh", "part", "slow"]);
}
/// What is no file is written as it is.
#[test]
fn a_batch_can_go_to_a_pipe() {
    let lab = Lab::new("pipe");
    lab.write("src/f", b"data", 5);
    assert!(Command::new("mkfifo").arg(lab.0.join("b")).status().unwrap().success());
    let cat = Command::new("cat").arg(lab.0.join("b")).stdout(File::create(lab.0.join("c")).unwrap()).spawn().unwrap();
    let (status, said) = lab.rsync(&["-a", "--only-write-batch=b", "src/", "dst/"]);
    assert_eq!((status, lab.end(cat, 5)), (0, 0), "{said}");
    assert_eq!((lab.rsync(&["-a", "--read-batch=c", "dst/"]).0, &*lab.read("dst/f")), (0, "data"));
    assert_eq!(names(&lab, "."), ["b", "b.sh", "c"]);
}

/// The script says the rules so that its reader takes them for what they are.
#[test]
fn the_rules_of_an_old_protocol_count_in_the_script() {
    let lab = Lab::new("old-rules");
    for protocol in ["--protocol=27", "--protocol=28", "--protocol=29"] {
        for (rule, kept) in [("P keep", true), ("P ke*", true), ("- keep", true), ("R keep", false), ("H x", false), ("+ x", false), ("S keep", false)] {
            lab.write("src/a", b"a", 5);
            for name in ["keep", "gone"] {
                lab.write(&format!("dst/{name}"), b"old", 5);
            }
            let (status, said) = lab.rsync(&["-a", protocol, "--delete", "-f", rule, "--only-write-batch=b", "src/", "dst/"]);
            assert_eq!(status, 0, "{said}");
            assert_eq!(script(&lab, "b.sh", &[]), 0, "{}", lab.read("said"));
            assert_eq!(["a", "keep", "gone"].map(|name| lab.exists(&format!("dst/{name}"))), [true, kept, false], "{protocol} {rule}");
            fs::remove_file(lab.0.join("dst/a")).unwrap();
        }
    }
    // The old form has nothing for these, so that the reader would not do what the writer did.
    for rules in [&["-f", "-! keep"][..], &["-f", ": .rules"], &["-f", "-/ keep"], &["-f", "P keep", "--delete-excluded"]] {
        for (protocol, wanted) in [("--protocol=28", 1), ("--protocol=29", 0)] {
            for name in ["b", "b.sh"] {
                let _ = fs::remove_file(lab.0.join(name));
            }
            let (status, said) = lab.rsync(&[&["-a", protocol, "--delete", "--only-write-batch=b", "src/", "dst/"], rules].concat());
            assert_eq!((status, lab.exists("b"), said.contains("filter rule")), (wanted, wanted == 0, wanted == 1), "{rules:?}: {said}");
        }
    }
}
/// The other side may know only an old protocol, which is what the batch and its script then have.
#[test]
fn the_script_has_the_protocol_that_was_agreed_on() {
    let lab = Lab::new("agreed");
    fs::write(lab.0.join("shell"), "shift\nexec sh -c \"$*\"\n").unwrap();
    let there = |name: &str| format!("h:{}/{name}/", lab.0.display());
    for (from, to) in [(there("src"), "dst/".to_owned()), ("src/".into(), there("dst"))] {
        for (protocol, option) in [(28, "--exclude-from='-'"), (29, "--filter='._-'")] {
            lab.write("src/a", b"a", 5);
            lab.write("dst/keep", b"old", 5);
            let far = format!("--rsync-path={RSYNC} --protocol={protocol}");
            let run = |rule: &str| lab.rsync(&["-a", "--delete", "-f", rule, "--write-batch=b", "-e", "sh shell", &far, &from, &to]);
            let (status, said) = run("P keep");
            assert_eq!((status, lab.read("b.sh").contains(option)), (0, true), "{protocol}: {said}");
            lab.write("base/keep", b"old", 5);
            lab.write("base/gone", b"old", 5);
            assert_eq!(script(&lab, "b.sh", &["base/"]), 0, "{}", lab.read("said"));
            assert_eq!(["a", "keep", "gone"].map(|name| lab.exists(&format!("base/{name}"))), [true, true, false], "{protocol}");
            // A rule that has no old form ends the run, and the older batch stays.
            let good = lab.read("b.sh");
            let (status, said) = run("-! keep");
            let refused = protocol == 28;
            assert_eq!((status, said.contains("filter rule"), lab.read("b.sh") == good), (refused.into(), refused, refused), "{said}");
        }
    }
}
/// The other side of a copy on one computer is this program too, and knows of the batch.
#[test]
fn lists_of_choices_do_not_stop_a_batch() {
    let lab = Lab::new("choices");
    lab.write("src/f", &chars(&[(5000, b'A')]), 5);
    for (n, (name, list, words)) in [
        ("RSYNC_CHECKSUM_LIST", "xxh128", "-a"), ("RSYNC_COMPRESS_LIST", "zstd", "-az"), ("RSYNC_CHECKSUM_LIST", "md5 & xxh128", "-a"),
    ].into_iter().enumerate() {
        let to = format!("to{n}/");
        let mut command = Command::new(RSYNC);
        let status = command.args([words, "--no-W", "--write-batch=b", "src/", &to]).current_dir(&lab.0).env(name, list).output().unwrap();
        assert!(status.status.success(), "{name}: {}", String::from_utf8_lossy(&status.stderr));
        assert_eq!(script(&lab, "b.sh", &["dst/"]), 0, "{}", lab.read("said"));
        assert_eq!(lab.read("dst/f"), lab.read("src/f"));
        fs::remove_file(lab.0.join("dst/f")).unwrap();
    }
}
