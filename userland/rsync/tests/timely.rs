//! Copies over a connection that is slow, stuck, or slow to end, and those with a daemon that says what it cannot give.
use std::{
    fs,
    process::Command,
    time::{Duration, Instant},
};

mod lab;
use lab::{Lab, RSYNC};

/// Write a script for `-e`, which gets the command of the server behind the host.
fn way(lab: &Lab, script: &str) -> String {
    lab.write("way", format!("shift\n{script}\n").as_bytes(), 0);
    format!("sh {}/way", lab.0.display())
}
fn server() -> String {
    format!("--rsync-path={RSYNC}")
}
/// The status of a run that gets a TERM after WAIT, or none, and whether it has ended within two seconds of that.
fn end(lab: &Lab, args: &[&str], wait: Option<u64>) -> (i32, bool, String) {
    let child = lab.start(args);
    if let Some(wait) = wait {
        std::thread::sleep(Duration::from_millis(wait));
        assert!(Command::new("kill").args(["-TERM", &child.id().to_string()]).status().unwrap().success());
    }
    let since = Instant::now();
    let status = lab.end(child, 20);
    (status, since.elapsed() < Duration::from_secs(2), lab.read("said"))
}

/// The list is far more than a pipe holds, and 4 KiB of it go every 0.3 seconds. That is slow, and not stuck.
#[test]
fn a_slow_connection_is_no_timeout() {
    let lab = Lab::new("slow");
    let long = "n".repeat(180);
    (0..3000).for_each(|n| lab.write(&format!("src/{n}{long}"), b"", 0));
    let script = "{ i=0; while [ $i -lt 12 ]; do dd bs=4096 count=1 2>/dev/null; sleep 0.3; i=$((i+1)); done; cat; } | \"$@\"";
    let (status, said) = lab.rsync(&["-r", "--timeout=1", "-e", &way(&lab, script), &server(), "src/", "h:dst/"]);
    assert_eq!((status, fs::read_dir(lab.0.join("dst")).unwrap().count()), (0, 3000), "{said}");
    // One buffer takes longer than the timeout at this speed.
    lab.write("one/f", &(0..25_000_u32).flat_map(|n| n.wrapping_mul(0x9e37_79b9).to_le_bytes()).collect::<Vec<_>>()[..40_000], 0);
    for (from, to) in [("one/", "h:two/"), ("h:one/", "three/")] {
        let (status, said) = lab.rsync(&["-r", "--timeout=1", "--bwlimit=20", "-e", &way(&lab, "\"$@\""), &server(), from, to]);
        assert_eq!(status, 0, "{from}: {said}");
    }
}

/// Much data for a side that reads no more of it, and for one that never did.
#[test]
fn nothing_holds_back_the_end_of_a_push() {
    let lab = Lab::new("stuck");
    lab.write("src/f", &vec![7; 20_000_000], 0);
    for script in ["{ dd bs=1000 count=300 2>/dev/null; sleep 5; } | \"$@\"", "sleep 5"] {
        let shell = way(&lab, script);
        let args = ["-r", "-e", &shell, &server(), "src/", "h:dst/"];
        assert!(matches!(end(&lab, &args, Some(500)), (20, true, _)), "{script}: {}", lab.read("said"));
        let args = [&["--timeout=1"][..], &args].concat();
        let start = Instant::now();
        let (status, ..) = end(&lab, &args, None);
        assert!(status == 30 && start.elapsed().as_secs() < 4, "{script}: {status}: {}", lab.read("said"));
    }
    // A pull has two threads that wait, and the status is that of the one whose clock runs out.
    let shell = way(&lab, "\"$@\" | { dd bs=1000 count=300 2>/dev/null; sleep 5; }");
    let args = ["-r", "-e", &shell, &server(), "h:src/", "dst/"];
    assert!(matches!(end(&lab, &args, Some(500)), (20, true, _)), "{}", lab.read("said"));
    let runs: Vec<_> = (0..8).map(|n| lab.start(&[&["--timeout=1"][..], &args[..5], &[&format!("dst{n}/")]].concat())).collect();
    for run in runs {
        assert_eq!(lab.end(run, 20), 30, "{}", lab.read("said"));
    }
}

/// All is copied, and the shell at the other end goes on, with the connection open or closed.
#[test]
fn the_last_wait_has_an_end_too() {
    let lab = Lab::new("late");
    lab.write("src/f", b"data", 0);
    let (open, closed) = ("\"$@\"; s=$?; sleep 5; exit $s", "\"$@\"; s=$?; exec >&- <&-; sleep 5; exit $s");
    for (from, to) in [("src/", "h:dst/"), ("h:src/", "dst/")] {
        for script in [open, closed] {
            let args = ["-r", "-e", &way(&lab, script), &server(), from, to];
            let (status, soon, said) = end(&lab, &args, Some(1000));
            assert!(status == 20 && soon, "{script} {from}: {status}: {said}");
        }
        let args = ["-r", "--timeout=1", "-e", &way(&lab, open), &server(), from, to];
        let start = Instant::now();
        let (status, _, said) = end(&lab, &args, None);
        assert!(status == 30 && start.elapsed().as_secs() < 4, "{from}: {status}: {said}");
        assert_eq!(lab.read("dst/f"), "data");
        // One that is only a little late has done its work.
        let args = ["-r", "--timeout=2", "-e", &way(&lab, &open.replace('5', "0.5")), &server(), from, to];
        assert_eq!(end(&lab, &args, None).0, 0, "{}", lab.read("said"));
    }
}

/// Nobody reads what the run shows any more.
#[test]
fn a_full_output_does_not_hold_back_the_end() {
    let lab = Lab::new("full");
    let long = "n".repeat(180);
    (0..2000).for_each(|n| lab.write(&format!("src/{n}{long}"), b"", 0));
    let script = format!("{{ {RSYNC} -rv src/ dst/ & echo $! > pid; wait $!; echo $? > status; }} | sleep 4");
    let mut child = Command::new("sh").args(["-c", &script]).current_dir(&lab.0).spawn().unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(lab.read("status"), "-", "the pipe is full");
    assert!(Command::new("kill").args(["-TERM", lab.read("pid").trim()]).status().unwrap().success());
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(lab.read("status"), "20\n");
    child.wait().unwrap();
}

/// A daemon of protocol 29, with this program behind it. It takes the version from the greeting.
const DAEMON: &str = r#"printf '@RSYNCD: 29.0\n'
read -r theirs; read -r module; printf '@RSYNCD: OK\n'
set --
while read -r arg && [ -n "$arg" ]; do set -- "$@" "$arg"; done
{ printf '\035\000\000\000'; cat; } | RSYNC "$@" 2>/dev/null | { dd bs=1 count=4 of=/dev/null 2>/dev/null; cat; }"#;

/// Nobody hears the status of a daemon, which says below protocol 30 only in a text that a file does not come, or
/// not at all.
#[test]
fn a_file_that_a_daemon_does_not_give_is_no_success() {
    let lab = Lab::new("daemon");
    lab.write("m/src/a", b"data", 0);
    lab.write("m/src/b", b"secret", 0);
    lab.write("m/full/b/x", b"", 0);
    let shell = way(&lab, &DAEMON.replace("RSYNC \"", &format!("{RSYNC} \"")));
    let run = |args: &[&str]| lab.rsync(&[&["-r", "--protocol=29", "-e", &shell][..], args].concat());
    let (status, said) = run(&["h::m/src/", "dst/"]);
    assert_eq!((status, &*lab.read("dst/b")), (0, "secret"), "{said}");
    let (status, said) = run(&["--stderr=client", "h::m/src/a", "h::m/src/none", "dst/"]);
    assert_eq!((status, said.contains("none")), (23, true), "{said}");
    // A folder that holds something is in the way.
    let (status, said) = run(&["src/", "h::m/full/"]);
    assert_eq!(status, 0, "{said}");
    lab.write("src/b", b"new", 0);
    let (status, said) = run(&["--stderr=client", "src/", "h::m/full/"]);
    assert_eq!((status, lab.exists("m/full/b/x")), (23, true), "{said}");
    lab.mode("m/src/b", 0);
    if fs::read(lab.0.join("m/src/b")).is_err() {
        fs::remove_file(lab.0.join("dst/b")).unwrap();
        for errors in ["--stderr=client", "--stderr=errors", "--stderr=all"] {
            let (status, said) = run(&[errors, "h::m/src/", "dst/"]);
            assert_eq!((status, lab.exists("dst/b")), (23, false), "{errors}: {said}");
        }
    }
}

/// The names of the other side go through no link of the folder that the user named, and not above it.
#[test]
fn a_list_of_the_other_side_stays_in_the_folder() {
    for (list, wanted) in [("f\nin/f\n", 0), ("link/secret\nf\n", 23), ("in/../link/secret\nf\n", 23), ("link/\nf\n", 23)] {
        let lab = Lab::new("names");
        lab.write("out/secret", b"secret", 0);
        lab.write("src/f", b"data", 0);
        lab.write("src/in/f", b"data", 0);
        std::os::unix::fs::symlink("../out", lab.0.join("src/link")).unwrap();
        lab.write("list", list.as_bytes(), 0);
        let (shell, server) = (way(&lab, "\"$@\""), server());
        for args in [&["-r"][..], &["-rL"], &["-r", "--no-relative"]] {
            let _ = fs::remove_dir_all(lab.0.join("dst"));
            let theirs = [args, &["--files-from=:list", "-e", &shell, &server, "src/", "h:dst/"]].concat();
            let (status, said) = lab.rsync(&theirs);
            assert_eq!((status, &*lab.read("dst/f")), (wanted, "data"), "{list:?} {args:?}: {said}");
            assert!(!lab.exists("dst/link/secret") && !lab.exists("dst/secret"), "{list:?} {args:?}: {said}");
        }
        // The user's own list goes where the user says.
        let (status, said) = lab.rsync(&["-r", "--files-from=list", "src/", "dst/"]);
        assert_eq!((status, lab.exists("dst/link/secret")), (0, list.starts_with("link/s") || list.starts_with("in/..")), "{list:?}: {said}");
    }
}
