use super::*;
use options::{Priority, Schedule, Step, TABLE};
use std::time::Duration;

fn read(words: &[&str]) -> Result<Options, Failure> {
    let args: Vec<OsString> = words.iter().map(OsString::from).collect();
    let parsed = bu_opt::getopt_native(TABLE, &args).unwrap();
    Options::read(&parsed)
}
fn refusal(words: &[&str]) -> String {
    match read(words).unwrap_err() {
        Failure::Usage(message) | Failure::Fatal(message) => message.into_string().unwrap(),
    }
}
fn schedule(text: &str) -> Schedule {
    Schedule::read(OsStr::new(text), 1).unwrap()
}
const fn wait(seconds: u64) -> Step {
    Step::Wait(Duration::from_secs(seconds))
}

#[test]
fn help_lists_every_option() {
    assert_eq!(bu_opt::unlisted(TABLE, HELP), Vec::<String>::new());
}

#[test]
fn schedules_are_steps_with_a_place_to_go_back_to() {
    use Step::Signal;
    let kill = [Signal(1), wait(5), Signal(9), wait(5)];
    assert_eq!(
        schedule("5"),
        Schedule {
            steps: kill.to_vec(),
            repeat: None
        }
    );
    let own = [Signal(15), wait(30), Signal(9)];
    assert_eq!(
        schedule("TERM/30/-9"),
        Schedule {
            steps: own.to_vec(),
            repeat: None
        }
    );
    let turns = [Signal(15), wait(1), Signal(9)];
    assert_eq!(
        schedule("-TERM/1/forever/KILL"),
        Schedule {
            steps: turns.to_vec(),
            repeat: Some(2)
        }
    );
    for text in [
        "",
        "TERM",
        "-9",
        "forever",
        "x/5",
        "TERM/",
        "/5",
        "SIGTERM/5",
        "TERM/forever",
    ] {
        assert!(Schedule::read(OsStr::new(text), 15).is_err(), "{text}");
    }
}

#[test]
fn masks_are_read_as_c_reads_numbers() {
    let mask = |text: &str| read(&["-S", "-x", "/bin/sh", "-k", text]).ok()?.umask;
    assert_eq!(mask("022"), Some(0o22));
    assert_eq!(mask("999"), Some(999));
    assert_eq!(mask("0x1F"), Some(31));
    assert_eq!(mask("0"), Some(0));
    for text in ["", "-1", "22x", " 08", "4294967296", "0x"] {
        assert_eq!(mask(text), None, "{text}");
    }
}

#[test]
fn priorities_have_the_limits_of_their_class() {
    let options = read(&["-S", "-x", "/bin/sh", "-P", "rr:4", "-I", "idle:3"]).unwrap();
    assert_eq!(
        options.policy,
        Some(Priority {
            name: "rr",
            number: 2,
            level: 4
        })
    );
    assert_eq!(
        options.io_class,
        Some(Priority {
            name: "idle",
            number: 3,
            level: 7
        })
    );
    let refused = |option: &str, value: &str| refusal(&["-S", "-x", "/bin/sh", option, value]);
    assert_eq!(
        refused("-P", "fifo"),
        "process scheduler priority less than min"
    );
    assert_eq!(
        refused("-P", "rr:100"),
        "process scheduler priority greater than max"
    );
    assert_eq!(refused("-P", "fifo:"), "invalid process scheduler priority");
    assert_eq!(
        refused("-I", "best-effort:8"),
        "IO scheduler priority greater than max"
    );
    assert_eq!(refused("-I", "be"), "invalid IO scheduler policy");
}

#[test]
fn a_command_line_that_cannot_be_used_says_why() {
    let need = "need at least one of --exec, --pid, --ppid, --pidfile, --user or --name";
    assert_eq!(refusal(&["-K"]), need);
    assert_eq!(refusal(&["-S", "-K"]), "only one command can be specified");
    assert_eq!(
        refusal(&["-S", "-n", "x"]),
        "--start needs --exec or --startas"
    );
    assert_eq!(
        refusal(&["-K", "--pid", "1", "-p", "x"]),
        "need either --pid or --pidfile, not both"
    );
    assert_eq!(
        refusal(&["-K", "--pid", "0"]),
        "pid value must be a number greater than 0"
    );
    assert_eq!(
        refusal(&["-K", "-n", "x", "--remove-pidfile"]),
        "--remove-pidfile requires --pidfile"
    );
}

#[test]
fn a_program_is_looked_for_from_the_root() {
    let exec = |words: &[&str]| read(words).unwrap().exec.unwrap();
    assert_eq!(exec(&["-K", "-x", "/bin/sh"]), "/bin/sh");
    assert_eq!(exec(&["-K", "-x", "bin/sh"]), "//bin/sh");
    assert_eq!(exec(&["-S", "-x", "/bin/sh", "-r", "/srv"]), "/srv//bin/sh");
}
