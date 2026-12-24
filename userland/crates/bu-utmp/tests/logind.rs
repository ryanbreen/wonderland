//! Session files in which each differs from the first in one point, and what Debian 13's
//! `who -u`, `who /var/run/utmp`, and `w` (coreutils 9.7-3 and procps 2:4.0.4-9) made of
//! each, with TZ=UTC and without a device for the terminal.
use bu_utmp::logind::{read, Session};

const START: &str = "UID=1\nLEADER=1\nREALTIME=1766500000000000\nSTATE=active\n";

/// The line, process, time, and host of each row, in the reference's order.
fn rows(fields: &str) -> Vec<String> {
    let text = |b: &[u8]| String::from_utf8(b.to_vec()).unwrap();
    Session::parse(format!("{START}{fields}").as_bytes())
        .records()
        .iter()
        .map(|r| format!("{} {} {} {} ({})", text(&r.user), text(&r.line), r.seconds, r.pid, text(&r.host)))
        .collect()
}

#[test]
fn a_session_shows_its_seat_and_its_terminal() {
    let plain = ["daemon tty3 1766500000 1 ()"];
    assert_eq!(rows("USER=daemon\nCLASS=user\nTTY=tty3\n"), plain);
    for class in ["CLASS=user-early", "CLASS=greeter", "CLASS=background", "CLASS=bogus", ""] {
        assert_eq!(rows(&format!("USER=daemon\n{class}\nTTY=tty3\n")), plain, "{class}");
    }
    for class in ["manager", "manager-early"] {
        assert!(rows(&format!("USER=daemon\nCLASS={class}\nTTY=tty3\n")).is_empty(), "{class}");
    }
    assert!(rows("CLASS=user\nTTY=tty3\n").is_empty(), "no user");
    assert!(rows("USER=daemon\nCLASS=user\nDISPLAY=:0\n").is_empty(), "no seat or terminal");
    assert_eq!(
        rows("USER=daemon\nCLASS=user\nTTY=tty2\nSEAT=seat0\nDISPLAY=:0\n"),
        ["daemon seat0 1766500000 1 ()", "daemon tty2 1766500000 1 ()"]
    );
    assert_eq!(
        rows("USER=daemon\nCLASS=user\nTTY=tty2\nREMOTE_HOST=h.example\n"),
        ["daemon tty2 1766500000 1 (h.example)"]
    );
    assert_eq!(
        rows("USER=daemon\nCLASS=user\nTTY=tty2\nREMOTE_USER=zed\nREMOTE_HOST=h.example\n"),
        ["daemon tty2 1766500000 1 (zed@h.example)"]
    );
    assert_eq!(rows("USER=daemon\nCLASS=user\nTTY=tty3\nLEADER=\nREALTIME=x\n"), ["daemon tty3 0 0 ()"]);
    assert_eq!(
        rows("# comment\nUSER=\"dae mon\"\nCLASS=user\nTTY='tty3'\nREMOTE_HOST=\"a\\\"b\"\n"),
        ["dae mon tty3 1766500000 1 (a\"b)"]
    );
    assert_eq!(rows("USER=dae\\ mon\nCLASS=user\nTTY=tty3\n"), ["dae mon tty3 1766500000 1 ()"]);
}

#[test]
fn w_counts_the_classes_of_people() {
    let counted = |class: &str| Session::parse(format!("USER=daemon\nCLASS={class}\n").as_bytes()).login();
    for class in ["user", "user-early", "user-light", "user-incomplete"] {
        assert!(counted(class), "{class}");
    }
    for class in ["greeter", "lock-screen", "background", "background-light", "manager", "none", ""] {
        assert!(!counted(class), "{class}");
    }
}

/// The reference passed over bad-name, x.ref, .hid, and #tmp1 beside these.
#[test]
fn only_names_of_letters_and_digits_are_sessions() {
    let root = std::env::temp_dir().join(format!("logind-test-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    for name in ["10", "c1", "bad-name", "x.ref", ".hid", "#tmp1"] {
        std::fs::write(root.join(name), format!("USER=u{name}\n")).unwrap();
    }
    std::fs::create_dir(root.join("7")).unwrap();
    let mut names: Vec<_> = read(&root).unwrap().into_iter().map(|s| s.user).collect();
    names.sort();
    assert_eq!(names, [b"u10", b"uc1"]);
    std::fs::remove_dir_all(&root).unwrap();
    assert!(read(&root).is_none());
}
