//! A file is searched, and its folder's rules are read, however long its path is, and with few
//! descriptors.
use std::{
    env, fs,
    process::{Command, Stdio},
};

/// One test alone, because it goes from folder to folder.
#[test]
fn a_long_path_is_no_matter() {
    let top = env::temp_dir().join(format!("rg-deep-{}", std::process::id()));
    fs::create_dir(&top).unwrap();
    env::set_current_dir(&top).unwrap();
    // None of these is what is meant in the tree.
    fs::write("needle", "no\n").unwrap();
    fs::write("other", "hit\n").unwrap();
    let name = "n".repeat(240);
    fs::create_dir("long").unwrap();
    env::set_current_dir("long").unwrap();
    for _ in 0..17 {
        fs::create_dir(&name).unwrap();
        env::set_current_dir(&name).unwrap();
    }
    fs::write("needle", "hit\n").unwrap();
    fs::write("other", "hit\n").unwrap();
    fs::write(".ignore", "other\n").unwrap();
    env::set_current_dir(&top).unwrap();

    let found = format!("long/{}needle", format!("{name}/").repeat(17));
    for limit in ["", "ulimit -n 64;"] {
        for way in ["-j1", "-j6", "-j8", "-L", "--sort=path", "--sortr=path", "--sort=modified", "--sort=created"] {
            for (args, want) in [("hit", format!("{found}:hit\n")), ("--files", format!("{found}\n"))] {
                let script = format!("{limit} exec \"$0\" --no-config {way} {args} long");
                let mut shell = Command::new("/bin/sh");
                shell.args(["-c", &script, env!("CARGO_BIN_EXE_rg")]).stdin(Stdio::null());
                let output = shell.output().unwrap();
                assert!(output.stderr.is_empty(), "{way}: {output:?}");
                let text = String::from_utf8(output.stdout).unwrap();
                assert_eq!((output.status.code(), text), (Some(0), want), "{limit} {way} {args}");
            }
        }
    }
    env::set_current_dir("/").unwrap();
    fs::remove_dir_all(&top).unwrap();
}
