//! Standard output that takes nothing. Debian's pgrep, of procps 4.0.4, ends with 1 and says so.
use std::process::{Command, Stdio};

fn run(redirect: &str, args: &[&str]) -> (Option<i32>, String) {
    let line = format!("exec \"$0\" \"$@\" {redirect}");
    let out = Command::new("/bin/sh")
        .args(["-c", &line, env!("CARGO_BIN_EXE_pgrep")])
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (out.status.code(), String::from_utf8(out.stderr).unwrap())
}

#[test]
fn output_that_fails_is_told() {
    let parent = std::process::id().to_string();
    // Another child, because pgrep does not name itself.
    let mut child = Command::new("/bin/cat")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let mut places = vec![(">&-", "Bad file descriptor")];
    if cfg!(target_os = "linux") {
        places.push((">/dev/full", "No space left on device"));
    }
    for (place, reason) in places {
        let told = (Some(1), format!("pgrep: write error: {reason}\n"));
        for option in ["-l", "-c"] {
            assert_eq!(
                run(place, &[option, "-P", &parent, "^cat$"]),
                told,
                "{place} {option}"
            );
        }
        // There is nothing to write.
        let quiet = (Some(1), String::new());
        assert_eq!(run(place, &["-P", &parent, "^absent$"]), quiet, "{place}");
    }
    drop(child.stdin.take());
    child.wait().unwrap();
}
