//! What is found deep in a tree is asked about in the folder that it is in, whatever is in the
//! current one, however long its path is, and with few descriptors.
use std::{
    env, fs,
    os::unix::fs::PermissionsExt,
    process::{Command, Stdio},
};

/// One test alone, because it goes from folder to folder.
#[test]
fn a_file_is_asked_about_where_it_is() {
    let top = env::temp_dir().join(format!("fd-deep-{}", std::process::id()));
    fs::create_dir(&top).unwrap();
    env::set_current_dir(&top).unwrap();
    // It is empty and can be run, and the one that is deep in the tree is neither.
    fs::write("report", "").unwrap();
    fs::set_permissions("report", fs::Permissions::from_mode(0o755)).unwrap();
    let deep = format!("tree{}", "/d".repeat(12));
    fs::create_dir_all(format!("{deep}/none")).unwrap();
    fs::write(format!("{deep}/report"), "full").unwrap();
    fs::set_permissions(format!("{deep}/report"), fs::Permissions::from_mode(0o644)).unwrap();
    // The walk leaves a full job of files to others.
    for i in 0..63 {
        fs::write(format!("{deep}/{i}"), "x").unwrap();
    }
    // No system takes the whole path of this one.
    let name = "n".repeat(240);
    fs::create_dir("long").unwrap();
    env::set_current_dir("long").unwrap();
    for _ in 0..17 {
        fs::create_dir(&name).unwrap();
        env::set_current_dir(&name).unwrap();
    }
    fs::write("needle", "x").unwrap();
    env::set_current_dir(&top).unwrap();

    let run = |limit: &str, threads: &str, args: &str| {
        let script = format!("{limit} exec \"$0\" -uu {threads} {args}");
        let mut shell = Command::new("/bin/sh");
        shell.args(["-c", &script, env!("CARGO_BIN_EXE_fd")]).current_dir(&top).stdin(Stdio::null());
        let output = shell.output().unwrap();
        assert!(output.stderr.is_empty(), "{output:?}");
        (output.status.code(), String::from_utf8(output.stdout).unwrap())
    };
    let report = format!("{deep}/report\n");
    let needle = format!("long/{}needle\n", format!("{name}/").repeat(17));
    for limit in ["", "ulimit -n 64;"] {
        for threads in ["-j1", "-j6", "-j8"] {
            let same = |args: &str, want: &str| {
                assert_eq!(run(limit, threads, args), (Some(0), want.into()), "{limit} {threads} {args}");
            };
            same("-tf -te '^report$' tree -X echo '{}'", "");
            same("-tf -te '^report$' tree -x echo '{}'", "");
            same("-tx . tree", "");
            same("-S-1b '^report$' tree", "");
            same("-S4b -tf . tree", &report);
            same("-td -te . tree", &format!("{deep}/none/\n"));
            same("--changed-before 1980-01-01 . tree", "");
            same("-tf -S+1b --changed-within 1d needle long", &needle);
            same("-L -tf needle long", &needle);
        }
    }
    env::set_current_dir("/").unwrap();
    fs::remove_dir_all(&top).unwrap();
}
