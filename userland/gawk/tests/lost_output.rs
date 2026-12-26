//! What was printed to a standard output that takes nothing. Each place that writes out what was
//! held back tells of it, by the rule of the name that it was printed under, and no later
//! success hides it.
use std::{
    fs::{self, File},
    process::{Command, Stdio},
};

/// The status, what the program says at the end if it gets there, and whether the loss is told.
/// On Linux standard output is /dev/full. Elsewhere it is a file that was opened to be read.
fn run(options: &[&str], program: &str, operands: &[&str]) -> String {
    let full = File::options().write(true).open("/dev/full");
    let output = Command::new(env!("CARGO_BIN_EXE_gawk"))
        .args(options)
        .arg(program)
        .args(operands)
        .stdin(Stdio::null())
        .stdout(full.unwrap_or_else(|_| File::open("/dev/null").unwrap()))
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    let text = String::from_utf8(output.stderr).unwrap();
    let went_on = text.lines().find_map(|line| line.strip_prefix("result "));
    let told = ["No space left on device", "Bad file descriptor"];
    let told = told.iter().any(|why| text.contains(why));
    let status = output.status.code().unwrap();
    let told = if told { "told" } else { "silent" };
    format!("{status} {} {told}", went_on.unwrap_or("-"))
}

/// A place, the program behind the first print, and the answer without and with
/// PROCINFO["NONFATAL"]. Behind a `|` is what Debian's gawk 5.2.1 answers on /dev/full if that is
/// something else.
type Row = (&'static str, &'static str, &'static str, &'static str);

const UNNAMED: &[Row] = &[
    ("the end", "", "1 - told", "1 - told"),
    ("exit", "exit 3", "3 - told", "3 - told"),
    ("fflush()", "r = fflush()", "2 - told", "0 -1 told"),
    ("fflush of all", "r = fflush(\"\")", "2 - told", "0 -1 told"),
    (
        "fflush by name",
        "r = fflush(\"/dev/stdout\")",
        "2 - told",
        "0 -1 told | 0 1 told",
    ),
    (
        "fflush by a name that is not open",
        "r = fflush(\"/dev/fd/1\")",
        "1 -1 told | 0 -1 silent",
        "1 -1 told | 0 -1 silent",
    ),
    ("system", "r = system(\"exit 4\")", "2 - told", "0 4 told"),
    ("empty system", "r = system(\"\")", "2 - told", "0 0 told"),
    (
        "pipe by print",
        "print \"c\" | \"cat >&2\"",
        "2 - told",
        "0  told",
    ),
    (
        "pipe by getline",
        "r = (\"echo a\" | getline)",
        "1 1 told",
        "1 1 told",
    ),
    (
        "coprocess by getline",
        "r = (\"echo a\" |& getline)",
        "1 1 told",
        "1 1 told",
    ),
    (
        "coprocess by print",
        "print \"c\" |& \"cat >&2\"",
        "1  told",
        "1  told",
    ),
    (
        "close",
        "r = close(\"/dev/stdout\")",
        "1 -1 told",
        "1 -1 told",
    ),
    (
        "warning",
        "r = log(-1) \"\" == 0",
        "1 0 told | 0 0 silent",
        "1 0 told | 0 0 silent",
    ),
    (
        "after it was told",
        "fflush(); r = fflush()",
        "2 - told",
        "0 0 told",
    ),
    (
        "after a success elsewhere",
        "getline x < \"/dev/null\"; close(\"/dev/null\"); r = fflush(\"/dev/stderr\")",
        "1 0 told",
        "1 0 told",
    ),
];

const NAMED: &[Row] = &[
    ("the end", "", "2 - told", "0 - silent"),
    ("fflush()", "r = fflush()", "2 - told", "0 -1 told"),
    ("fflush by name", "r = fflush(f)", "2 - told", "0 -1 silent"),
    ("system", "r = system(\"exit 4\")", "2 - told", "0 4 told"),
    (
        "pipe by print",
        "print \"c\" | \"cat >&2\"",
        "2 - told",
        "0  told",
    ),
    (
        "pipe by getline",
        "r = (\"echo a\" | getline)",
        "2 1 told",
        "0 1 silent",
    ),
    (
        "coprocess by getline",
        "r = (\"echo a\" |& getline)",
        "2 1 told",
        "0 1 silent",
    ),
    (
        "close",
        "r = close(f)",
        "2 - told | 2 - silent",
        "0 -1 silent | 0 0 silent",
    ),
];

#[test]
fn each_place_tells_of_lost_output() {
    let firsts = [
        ("print \"x\"", UNNAMED),
        ("f = \"/dev/fd/1\"; print \"x\" > f", NAMED),
    ];
    let mut wrong = String::new();
    for (first, rows) in firsts {
        for (place, then, fatal, goes_on) in rows {
            for (rule, answers) in [("", fatal), ("PROCINFO[\"NONFATAL\"]; ", goes_on)] {
                let last = if place.starts_with("the end") || *place == "exit" {
                    ""
                } else {
                    "; print \"result \" r > \"/dev/stderr\""
                };
                let found = run(
                    &[],
                    &format!("BEGIN {{ {rule}{first}; {then}{last} }}"),
                    &[],
                );
                let expected = answers.split(" | ").next().unwrap();
                if found != expected {
                    wrong += &format!("{rule}{first}, {place}: {found}, and not {expected}\n");
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
}

// Debian's gawk is silent about the first, with status 0. The name that nothing was printed
// under has no say.
#[test]
fn a_name_answers_for_its_own_output() {
    for (program, answer) in [
        (
            r#"BEGIN { f = "/dev/fd/1"; PROCINFO[f, "NONFATAL"]; printf "%s", "" > f; print "x" }"#,
            "1 - told",
        ),
        (
            r#"BEGIN { f = "/dev/fd/1"; PROCINFO[f, "NONFATAL"]; print "x" > f; print "y"; system("") }"#,
            "2 - told",
        ),
        (
            r#"BEGIN { f = "/dev/fd/1"; PROCINFO["-", "NONFATAL"]; print "x"; print "y" > f }"#,
            "2 - told",
        ),
    ] {
        assert_eq!(run(&[], program, &[]), answer, "{program}");
    }
}

#[test]
fn an_edit_keeps_what_was_lost_before_it() {
    let path = std::env::temp_dir().join(format!("gawk-lost-{}", std::process::id()));
    let name = path.to_str().unwrap();
    // Debian's edits the file too, and is silent about the header, with status 0.
    for rule in ["", "PROCINFO[\"NONFATAL\"]; "] {
        fs::write(&path, "1\n2\n").unwrap();
        let program = format!("BEGIN {{ {rule}print \"header\" }} {{ print $1 \"x\" }}");
        assert_eq!(run(&["-i", "inplace"], &program, &[name]), "1 - told");
        assert_eq!(fs::read_to_string(&path).unwrap(), "1x\n2x\n");
    }
    fs::remove_file(&path).unwrap();
}
