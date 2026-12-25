use super::*;

#[test]
fn failed_output_does_not_drop_later_settings() {
    let root = std::env::temp_dir().join(format!("sysctl-output-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::create_dir_all(root.join("proc/sys/kernel")).unwrap();
    fs::create_dir_all(root.join("etc/sysctl.d")).unwrap();
    let key = root.join("proc/sys/kernel/domainname");
    let first = root.join("etc/sysctl.d/10-first.conf");
    let last = root.join("etc/sysctl.conf");
    fs::write(&first, b"kernel.domainname=first\n").unwrap();
    fs::write(&last, b"kernel.domainname=last\n").unwrap();

    let values = [
        vec!["-p".into(), first.into_os_string(), last.into_os_string()],
        vec!["--system".into()],
        vec![
            "kernel.domainname=first".into(),
            "kernel.domainname=last".into(),
        ],
    ]
    .map(|args| {
        fs::write(&key, "old\n").unwrap();
        // A zero-length destination fails on the first byte of output.
        let err = run(&args, &root, &mut &mut [][..]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::WriteZero);
        fs::read_to_string(&key).unwrap()
    });
    fs::remove_dir_all(root).unwrap();
    assert_eq!(values, ["last\n"; 3]);
}

#[test]
fn system_masks_by_basename_sorts_across_directories_and_applies_local_last() {
    let root = std::env::temp_dir().join(format!("sysctl-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    for dir in ["proc/sys/kernel", "etc/sysctl.d", "usr/lib/sysctl.d"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    let key = root.join("proc/sys/kernel/domainname");
    fs::write(&key, b"old\n").unwrap();
    for (path, value) in [
        ("usr/lib/sysctl.d/10-a.conf", "masked"),
        ("etc/sysctl.d/10-a.conf", "first"),
        ("usr/lib/sysctl.d/20-b.conf", "second"),
        ("etc/sysctl.conf", "last"),
    ] {
        fs::write(
            root.join(path),
            format!("ignored.key=skip\nkernel.domainname = {value}\n"),
        )
        .unwrap();
    }
    let mut out = Vec::new();
    let result = run(
        &["--system", "-r", "^kernel\\."].map(OsString::from),
        &root,
        &mut out,
    );
    let last = fs::read(key).unwrap();
    fs::remove_dir_all(root).unwrap();
    assert!(result.unwrap());
    assert_eq!(last, b"last\n");
    let lines: Vec<_> = out
        .split(|b| *b == b'\n')
        .filter(|s| s.starts_with(b"kernel."))
        .collect();
    assert_eq!(
        lines,
        [
            b"kernel.domainname = first".as_slice(),
            b"kernel.domainname = second",
            b"kernel.domainname = last"
        ]
    );
}

/// A tree of keys in a folder of its own: (path, content, mode).
struct Tree(PathBuf);

impl Tree {
    fn new(name: &str, keys: &[(&str, &str, u32)]) -> Self {
        let root = std::env::temp_dir().join(format!("sysctl-{name}-{}", std::process::id()));
        for (key, text, mode) in keys {
            let path = root.join(PROC).join(key);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(*mode)).unwrap();
        }
        Self(root)
    }

    fn run(&self, args: &[&str]) -> (bool, String) {
        let mut out = Vec::new();
        let args: Vec<_> = args.iter().map(OsString::from).collect();
        let ok = run(&args, &self.0, &mut out).unwrap();
        (ok, String::from_utf8(out).unwrap())
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn every_line_of_a_value_stands_under_its_name() {
    let tree = Tree::new(
        "lines",
        &[
            ("a/modes", "file\npipe\n", 0o444),
            ("a/none", "", 0o444),
            ("a/blank", "\n", 0o444),
        ],
    );
    let modes = |args: &[&str]| tree.run(args).1;
    assert_eq!(modes(&["a.modes"]), "a.modes = file\na.modes = pipe\n");
    assert_eq!(modes(&["-n", "a.modes"]), "file\npipe\n");
    assert_eq!(modes(&["-b", "a.modes"]), "filepipe");
    assert_eq!(modes(&["-N", "a.modes"]), "a.modes\n");
    assert_eq!(
        tree.run(&["a.none", "a.blank"]),
        (true, "a.blank = \n".into())
    );
}

#[test]
fn a_listing_leaves_out_what_the_original_does() {
    let tree = Tree::new(
        "listing",
        &[
            ("net/eth0.1/on", "1\n", 0o644),
            ("net/eth0.1/retrans_time", "2\n", 0o644),
            ("net/flush", "", 0o200),
            ("vm/stat_refresh", "", 0o600),
        ],
    );
    assert_eq!(tree.run(&["-a"]), (true, "net.eth0/1.on = 1\n".into()));
    assert_eq!(tree.run(&["net/"]), tree.run(&["-a"]));
    assert_eq!(
        tree.run(&["-aN", "--deprecated"]).1,
        "net.eth0/1.on\nnet.eth0/1.retrans_time\n"
    );
    // A user who names one gets it.
    assert_eq!(
        tree.run(&["net/eth0.1/retrans_time"]).1,
        "net.eth0/1.retrans_time = 2\n"
    );
    assert_eq!(tree.run(&["net.flush"]), (true, String::new()));
    assert!(!tree.run(&["net/eth0.1/on/"]).0);
}

#[test]
fn a_dry_run_writes_nothing_and_says_so_when_quiet() {
    let tree = Tree::new("dry", &[("a/b", "1\n", 0o644), ("a/fixed", "1\n", 0o444)]);
    assert_eq!(
        tree.run(&["--dry-run", "-q", "a.b=2", "a.b"]).1,
        "a.b = 2\na.b = 1\n"
    );
    assert_eq!(tree.run(&["--dry-run", "a.fixed=2"]), (true, String::new()));
    assert!(!tree.run(&["--dry-run", "a.none=2"]).0);
}

/// The original shows its help after the message, and reports success.
#[test]
fn an_unknown_option_does_not_fail() {
    let tree = Tree::new("unknown", &[("a/b", "1\n", 0o644)]);
    assert_eq!(tree.run(&["--nosuch", "a.b=2"]), (true, String::new()));
    assert_eq!(tree.run(&["a.b"]).1, "a.b = 1\n");
}

#[test]
fn a_setting_that_may_fail_never_counts_as_made() {
    let tree = Tree::new(
        "optional",
        &[("a/b", "1\n", 0o644), ("a/fixed", "1\n", 0o444)],
    );
    let file = tree.0.join("file.conf");
    fs::write(&file, "-a.none = 3\n-a.fixed = 3\nbad line\na.b = 2\n").unwrap();
    let args = ["-p", file.to_str().unwrap()];
    assert_eq!(tree.run(&args), (true, "a.b = 2\n".into()));
    fs::write(&file, "a.none = 3\na.b = 4\n").unwrap();
    assert_eq!(tree.run(&args), (false, "a.b = 4\n".into()));
}

#[test]
fn a_pattern_in_a_file_leaves_keys_named_elsewhere_alone() {
    let keys = ["all", "eth0", "eth0.1", "eth1", "lo"].map(|name| format!("net/conf/{name}/rp"));
    let tree = Tree::new("glob", &keys.each_ref().map(|key| (&key[..], "0\n", 0o644)));
    let files = tree.0.join("etc/sysctl.d");
    fs::create_dir_all(&files).unwrap();
    let first = "net.conf.*.rp = 1\n-net.conf.lo.rp\nnet.conf.absent*.rp = 1\nnet.*.rp = 9\n";
    fs::write(files.join("a.conf"), first).unwrap();
    // A directory in the place of a file is reported, and the next file read.
    fs::create_dir(files.join("b.conf")).unwrap();
    fs::write(
        files.join("c.conf"),
        "net/conf/eth0.1/rp = 2\nnet.conf.eth[!0].rp = 3\n",
    )
    .unwrap();
    let ok = tree.run(&["--system"]).0;
    let read = |key: &String| fs::read_to_string(tree.0.join(PROC).join(key)).unwrap();
    assert_eq!(
        keys.each_ref().map(read),
        ["1\n", "1\n", "2\n", "3\n", "0\n"]
    );
    assert!(!ok);
    fs::remove_dir(files.join("b.conf")).unwrap();
    assert!(tree.run(&["--system"]).0);
    // On the command line a pattern is a name.
    assert!(!tree.run(&["net.conf.*.rp=4"]).0);
}

#[test]
fn system_settings_without_a_place_to_make_them_fail() {
    let tree = Tree::new("nowhere", &[]);
    fs::create_dir_all(tree.0.join("etc")).unwrap();
    assert!(tree.run(&["--system"]).0);
    fs::write(tree.0.join("etc/sysctl.conf"), "kernel.x = 1\n").unwrap();
    assert!(!tree.run(&["--system"]).0);
    // An empty folder is what a missing mount leaves.
    fs::create_dir_all(tree.0.join(PROC)).unwrap();
    assert!(!tree.run(&["--system"]).0);
    fs::write(tree.0.join(PROC).join("other"), "1\n").unwrap();
    assert!(tree.run(&["--system"]).0);
}
