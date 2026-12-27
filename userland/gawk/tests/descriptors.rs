use std::{
    fs::{self, File, OpenOptions},
    io::{Seek, SeekFrom},
    process::Command,
};

// Another open of /dev/fd/2 would empty a log, and one of /dev/fd/0 would
// start again at the beginning.
#[test]
fn a_descriptor_is_not_opened_again() {
    let folder = std::env::temp_dir().join(format!("gawk-descriptors-{}", std::process::id()));
    fs::create_dir(&folder).unwrap();
    let (log, input) = (folder.join("log"), folder.join("input"));
    fs::write(&log, "kept\n").unwrap();
    fs::write(&input, "one\ntwo\n").unwrap();
    let mut input = File::open(&input).unwrap();
    input.seek(SeekFrom::Start(4)).unwrap();
    let status = Command::new(env!("CARGO_BIN_EXE_gawk"))
        .args([r#"{print "new", $0 > "/dev/fd/2"}"#, "/dev/fd/0"])
        .stdin(input)
        .stderr(OpenOptions::new().append(true).open(&log).unwrap())
        .status()
        .unwrap();
    let text = fs::read_to_string(&log).unwrap();
    fs::remove_dir_all(&folder).unwrap();
    assert!(status.success());
    assert_eq!(text, "kept\nnew two\n");
}

// Standard output is held back in a block, and a warning is not.
#[test]
fn what_was_printed_comes_before_a_warning() {
    let log = std::env::temp_dir().join(format!("gawk-order-{}", std::process::id()));
    let file = File::create(&log).unwrap();
    let status = Command::new(env!("CARGO_BIN_EXE_gawk"))
        .arg(r#"BEGIN { print "one"; x = log(-1); print "two" }"#)
        .stdout(file.try_clone().unwrap())
        .stderr(file)
        .status()
        .unwrap();
    let text = fs::read_to_string(&log).unwrap();
    fs::remove_file(&log).unwrap();
    assert!(status.success());
    let lines: Vec<_> = text.lines().collect();
    assert!(
        matches!(lines[..], ["one", warning, "two"] if warning.contains("warning: log")),
        "{text}"
    );
}

// A file that gave up its place goes on at its end, also from another folder.
#[test]
fn more_files_than_a_process_may_have() {
    let folder = std::env::temp_dir().join(format!("gawk-many-{}", std::process::id()));
    fs::create_dir(&folder).unwrap();
    let program = r#"BEGIN {
        for (i = 0; i < 40; i++) print i > ("f" i)
        "echo command" | getline said
        print system("cat f0 > copy"), said, chdir("/")
        for (i = 0; i < 40; i++) print "more" > ("f" i)
    }"#;
    let out = Command::new("/bin/sh")
        .args(["-c", r#"ulimit -n 20; exec "$0" -l filefuncs "$1""#])
        .args([env!("CARGO_BIN_EXE_gawk"), program])
        .current_dir(&folder)
        .output()
        .unwrap();
    let texts: Vec<_> = (0..40)
        .map(|i| fs::read_to_string(folder.join(format!("f{i}"))).unwrap_or_default())
        .collect();
    let copy = fs::read_to_string(folder.join("copy")).unwrap_or_default();
    fs::remove_dir_all(&folder).unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "0 command 0\n");
    assert_eq!(copy, "0\n");
    for (i, text) in texts.iter().enumerate() {
        assert_eq!(*text, format!("{i}\nmore\n"));
    }
}

// Each process goes on at the end of a file that both have open, whichever of them gave it up.
#[test]
fn a_file_of_two_processes_gives_up_its_place() {
    let folder = std::env::temp_dir().join(format!("gawk-fork-{}", std::process::id()));
    fs::create_dir(&folder).unwrap();
    let program = r#"function crowd(name) { for (i = 0; i < 40; i++) print i > (name i) }
    BEGIN {
        print "first" > "report"
        fflush()
        if (fork() == 0) {
            if (who == "child") crowd("c")
            print "child" > "report"
            exit
        }
        wait()
        if (who == "parent") crowd("p")
        print "parent" > "report"
        fflush()
        if (fork() == 0) {
            print "second child" > "report"
            exit
        }
        wait()
        print "end" > "report"
    }"#;
    for who in ["child", "parent"] {
        let out = Command::new("/bin/sh")
            .args(["-c", r#"ulimit -n 20; exec "$0" -l fork -v who="$1" "$2""#])
            .args([env!("CARGO_BIN_EXE_gawk"), who, program])
            .current_dir(&folder)
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stderr), "", "{who}");
        let text = fs::read_to_string(folder.join("report")).unwrap();
        assert_eq!(text, "first\nchild\nparent\nsecond child\nend\n", "{who}");
    }
    fs::remove_dir_all(&folder).unwrap();
}

// The program ends before anything is opened, whatever it is that finds no room.
#[test]
fn a_fatal_warning_of_too_many_files_comes_first() {
    let folder = std::env::temp_dir().join(format!("gawk-fatal-{}", std::process::id()));
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("victim"), "kept\n").unwrap();
    let last = [
        r#"print "new" > "victim""#,
        r#"print "new" | "cat > victim""#,
        r#""echo new > victim" | getline"#,
        r#"getline < "victim""#,
        "getline",
        // On macOS a command needs no room here.
        #[cfg(target_os = "linux")]
        r#"system("echo new > victim")"#,
    ];
    for last in last {
        let program = format!(
            r#"BEGIN {{
                PROCINFO["NONFATAL"] = 1
                for (i = 0; i < 17; i++) print i > ("f" i)
                {last}
                print "not here"
            }}"#
        );
        let script = r#"ulimit -n 20; exec "$0" --lint=fatal "$1" victim"#;
        let out = Command::new("/bin/sh")
            .args(["-c", script, env!("CARGO_BIN_EXE_gawk"), &program])
            .current_dir(&folder)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(
            said.contains("fatal: reached system limit"),
            "{last}: {said}"
        );
        assert_eq!(out.status.code(), Some(2), "{last}");
        assert_eq!(String::from_utf8_lossy(&out.stdout), "", "{last}");
        let text = fs::read_to_string(folder.join("victim")).unwrap();
        assert_eq!(text, "kept\n", "{last}");
    }
    fs::remove_dir_all(&folder).unwrap();
}
