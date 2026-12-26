use super::*;

/// A proc(5) tree of processes with a name each, and the locks of their file 3.
fn tree(name: &str, processes: &[(u32, &[u8], &str)]) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("lslocks-{name}-{}", std::process::id()));
    for (pid, command, lock) in processes {
        let folder = root.join(format!("proc/{pid}"));
        fs::create_dir_all(folder.join("fdinfo")).unwrap();
        fs::write(folder.join("comm"), command).unwrap();
        fs::write(folder.join("fdinfo/3"), format!("pos:\t0\nlock:\t1: {lock}\n")).unwrap();
    }
    root
}

fn show(data: &str, root: &std::path::Path, options: &Options, names: &[&str]) -> String {
    let find = |name: &&str| COLUMNS.iter().find(|known| known.0.name == *name).unwrap().0;
    let columns: Vec<_> = names.iter().map(find).collect();
    let rows = rows(data.as_bytes(), &Proc::new(root), options, &columns);
    let mut out = Vec::new();
    Table { name: "locks", columns, rows, flat: true, ..Table::default() }.print(&mut out, options.format, true).unwrap();
    String::from_utf8(out).unwrap()
}

#[test]
fn a_waiting_lock_names_its_blocker() {
    let table = "2: POSIX  ADVISORY  WRITE 70 08:1a:555 19 EOF\n2: -> POSIX  ADVISORY  READ 80 08:1a:555 32 60\n\
                 3: LEASE  <none>:0 is no file\n";
    let options = Options { pid: 80, format: Format::Raw, ..Options::default() };
    let names = ["PID", "MODE", "START", "END", "BLOCKER", "MAJ:MIN", "INODE"];
    let expected = "PID MODE START END BLOCKER MAJ:MIN INODE\n80 READ* 32 60 70 8:26 555\n";
    assert_eq!(show(table, "/absent".as_ref(), &options, &names), expected);
}

/// `exec 9>file; flock 9` in a shell: flock(1) took the lock and has ended.
#[test]
fn a_lock_belongs_to_who_has_the_file_when_its_owner_has_ended() {
    let lock = "FLOCK  ADVISORY  WRITE 86467 00:5e:3 0 EOF";
    let ofd = "OFDLCK ADVISORY  READ -1 00:5e:4 0 9";
    let root = tree("ended", &[(52, b"sh\n", lock), (68, b"sleep\n", lock), (90, b"db\n", ofd)]);
    let data = format!("11: {lock}\n12: {ofd}\n13: {}\n", ofd.replace(":4", ":5"));
    let names = ["COMMAND", "PID", "HOLDERS"];
    let expected = "COMMAND PID HOLDERS\n(undefined) -1 \ndb 90 90,db,3\nsh 52 52,sh,3\\x0a68,sleep,3\n";
    let options = Options { format: Format::Raw, ..Options::default() };
    assert_eq!(show(&data, &root, &options, &names), expected);
    let options = Options { pid: 52, format: Format::Json, ..Options::default() };
    assert!(show(&data, &root, &options, &names).contains("\"holders\": [\n             \"52,sh,3\", \"68,sleep,3\"\n"));
    fs::remove_dir_all(root).unwrap();
}

/// The PIDs are larger than any that Linux gives, so no real process has them.
#[test]
fn locks_that_look_alike_have_an_owner_each() {
    let lock = "OFDLCK ADVISORY  READ -1 00:5e:4 0 9";
    let root = tree("alike", &[(5_000_001, b"a\n", lock), (5_000_002, b"b,3\n1,c\n", lock)]);
    let data = format!("1: {lock}\n2: {lock}\n3: {lock}\n");
    let options = |pid| Options { pid, format: Format::Raw, ..Options::default() };
    let names = ["COMMAND", "PID"];
    assert_eq!(show(&data, &root, &options(0), &names[1..]), "PID\n-1\n5000002\n5000001\n");
    assert_eq!(show(&data, &root, &options(5_000_001), &names), "COMMAND PID\na 5000001\n");
    let expected = "HOLDERS\n5000001,a,3\\x0a5000002,b,3?1,c,3\n";
    assert_eq!(show(&data, &root, &options(5_000_002), &["HOLDERS"]), expected);
    fs::remove_dir_all(root).unwrap();
}

/// The last mount of the device, as with the original.
#[test]
fn a_file_that_nobody_may_see_shows_its_mount() {
    let root = tree("mount", &[]);
    fs::create_dir_all(root.join("proc/self")).unwrap();
    let mounts = "1 1 0:2 / /first rw - ext4 a rw\n2 1 0:2 / /d\\040x rw - ext4 a rw\n3 1 0:3 / /other rw - ext4 b rw\n";
    fs::write(root.join("proc/self/mountinfo"), mounts).unwrap();
    let data = "1: FLOCK ADVISORY WRITE 9 00:02:77 0 EOF\n2: FLOCK ADVISORY WRITE 9 00:09:77 0 EOF\n";
    assert_eq!(show(data, &root, &Options::default(), &["PATH"]), "PATH\n...\n/d x...\n");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_command_cannot_split_rows() {
    let root = tree("bytes", &[(70, b"a\n\x1b\x07\xff \\\xc3\xa9\n", "")]);
    let data = "2: POSIX ADVISORY WRITE 70 08:1a:555 19 EOF\n";
    let options = |format| Options { format, ..Options::default() };
    let table = show(data, &root, &options(Format::Table), &["COMMAND"]);
    assert_eq!(table, "COMMAND\na\\x0a\\x1b\\x07\\xff \\\u{e9}\n");
    let raw = show(data, &root, &options(Format::Raw), &["COMMAND"]);
    assert_eq!(raw, "COMMAND\na\\x0a\\x1b\\x07\\xff\\x20\\x5c\\xc3\\xa9\n");
    fs::remove_dir_all(root).unwrap();
}
