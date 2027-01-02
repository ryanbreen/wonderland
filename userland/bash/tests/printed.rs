//! What `--pretty-print` writes for the scripts of the suite. The goldens have
//! its layout, and this shows that the text means the same.
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

/// These write numbers of their own lines, their history, or the text of
/// commands, whose layout changes.
const SHOWS_ITSELF: &[&str] = &[
    "calls",
    "counted-loops",
    "debugger-traps",
    "history-events",
    "history-joined",
    "history-lines",
    "history-of-empty-lines",
    "history-options",
    "lines-of-messages",
    "options-of-patterns",
    "script-log",
    "script-strict",
    "substitutions-normalized",
    "trace",
    "trace-commands",
    "trap-debug",
    "trap-err",
    "trap-lines",
];

/// The meaning of these depends on settings that they change, and which are
/// not there while they are only read.
const SETS: &[&str] = &[
    "compatibility-groups-51",
    "compatibility-levels",
    "more-options",
];

/// Commands that wait behind the text of a here-document. Bash 5.2 leaves out
/// the first semicolon after it, and puts two commands in one.
const BEHIND_TEXT: &str = "
read -r x <<E && echo \"$x\"; echo b; echo c
one
E
while read -r x <<E && [ -n \"$x\" ]; do echo \"$x\"; break; done; echo a; echo b
one
E
until ! read -r x <<E || [ -z \"$x\" ]; do echo \"$x\"; break; echo no; done; echo a
one
E
if false; then echo no; elif read -r x <<E && [ -n \"$x\" ]; then echo \"$x\"; echo a; else echo b; echo c; fi; echo d
one
E
while cat <<E | read -r x && [ $((++n)) = 1 ]; do { echo 1; echo 2; }; (echo 3; echo 4); done; echo 5
one
E
for x in 1 2; do cat <<E && echo $x; echo a; echo b; done; echo c
one
E
{ cat <<E && echo a; }; echo b; echo c
one
E
case x in x) cat <<E && echo a; echo b; echo c;; esac; echo d
one
E
f() { while read -r x <<E && [ -n \"$x\" ]; do echo \"$x\"; return; done; echo no; }; f; echo e
one
E
";

fn bash(dir: &Path, script: &[u8], options: &[&str]) -> Output {
    let _ = fs::remove_dir_all(dir);
    let (bin, work) = (dir.join("bin"), dir.join("work"));
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&work).unwrap();
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_bash"), bin.join("bash")).unwrap();
    let file = dir.join("script");
    fs::write(&file, script).unwrap();
    Command::new(bin.join("bash"))
        .args(options)
        .env_clear()
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env("HOME", &work)
        .env("LC_ALL", "C")
        .current_dir(&work)
        .stdin(Stdio::from(File::open(file).unwrap()))
        .output()
        .unwrap()
}

/// Print a script. One that turns extended patterns on needs them here.
fn print(dir: &Path, script: &[u8]) -> Option<Vec<u8>> {
    let output = bash(dir, script, &["--pretty-print", "-O", "extglob"]);
    output.status.success().then_some(output.stdout)
}

/// The lines of a script with commands. What comes after a here-document on
/// the same line gets one of its own when it is printed again.
fn commands(text: &[u8]) -> Vec<&[u8]> {
    let lines = text.split(|&b| b == b'\n').filter(|line| !line.is_empty());
    lines
        .map(|line| line.strip_prefix(b" ").unwrap_or(line))
        .collect()
}

/// Output without the numbers of lines.
fn unnumbered(output: &[u8]) -> String {
    let text = String::from_utf8_lossy(output);
    let mut parts = text.split("line ");
    let mut result = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        result += "line ";
        result += part.trim_start_matches(|c: char| c.is_ascii_digit());
    }
    result
}

fn check(id: &str, script: &[u8], dir: &Path) -> Result<(), String> {
    let Some(printed) = print(dir, script) else {
        if SETS.contains(&id) {
            return Ok(());
        }
        return Err("it has an error".into());
    };
    let again = print(dir, &printed).unwrap_or_default();
    if commands(&printed) != commands(&again) {
        return Err("it is not the same when it is printed again".into());
    }
    if SHOWS_ITSELF.contains(&id) || SETS.contains(&id) {
        return Ok(());
    }
    let (first, second) = (bash(dir, script, &[]), bash(dir, &printed, &[]));
    for (first, second) in [(first.stdout, second.stdout), (first.stderr, second.stderr)] {
        let (first, second) = (unnumbered(&first), unnumbered(&second));
        if first != second {
            let differs = first.lines().zip(second.lines()).find(|(a, b)| a != b);
            return Err(format!("the output differs: {differs:?}"));
        }
    }
    Ok(())
}

#[test]
fn printed_scripts_do_the_same() {
    let inputs = Path::new(env!("CARGO_MANIFEST_DIR")).join("suite/inputs");
    let mut inputs: Vec<PathBuf> = fs::read_dir(inputs)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    inputs.sort();
    assert!(inputs.len() > 150);
    let share = inputs.len().div_ceil(3);
    let threads: Vec<_> = inputs
        .chunks(share)
        .enumerate()
        .map(|(n, inputs)| {
            let inputs = inputs.to_vec();
            std::thread::spawn(move || {
                let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("printed-{n}"));
                let mut wrong = Vec::new();
                for input in inputs {
                    let id = input.file_stem().unwrap().to_str().unwrap();
                    if let Err(reason) = check(id, &fs::read(&input).unwrap(), &dir) {
                        wrong.push(format!("{id}: {reason}"));
                    }
                }
                fs::remove_dir_all(dir).unwrap();
                wrong
            })
        })
        .collect();
    let wrong: Vec<_> = threads
        .into_iter()
        .flat_map(|t| t.join().unwrap())
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn commands_behind_a_here_document_stay_apart() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("printed-behind");
    let result = check("behind", BEHIND_TEXT.as_bytes(), &dir);
    let output = bash(&dir, BEHIND_TEXT.as_bytes(), &[]);
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(result, Ok(()));
    let text = "one b c one a b one a one a d 1 2 3 4 5 one 1 a b one 2 a b c \
                one a b c one a b c d one e";
    let words: Vec<_> = text.split(' ').collect();
    let written = String::from_utf8(output.stdout).unwrap();
    assert_eq!(written.split_whitespace().collect::<Vec<_>>(), words);
}

/// The action for EXIT cleans up, so it runs on every way out. For input that
/// cannot be read, bash 5.2 leaves it out.
#[test]
fn printing_runs_the_exit_trap() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("printed-exit");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("env"), "trap 'echo $? >done' EXIT\n").unwrap();
    fs::write(dir.join("good"), "echo a\n").unwrap();
    fs::write(dir.join("wrong"), "echo a\nfi\n").unwrap();
    let unwritable = || Stdio::from(File::open("/dev/null").unwrap());
    for (input, output, status) in [
        ("good", Stdio::null(), 0),
        ("wrong", Stdio::null(), 2),
        (".", Stdio::null(), 2),
        ("good", unwritable(), 2),
    ] {
        let ended = Command::new(env!("CARGO_BIN_EXE_bash"))
            .arg("--pretty-print")
            .env("BASH_ENV", "./env")
            .current_dir(&dir)
            .stdin(Stdio::from(File::open(dir.join(input)).unwrap()))
            .stdout(output)
            .stderr(Stdio::null())
            .status()
            .unwrap();
        let done = fs::read_to_string(dir.join("done"));
        assert_eq!(done.ok(), Some(format!("{status}\n")), "{input}");
        assert_eq!(ended.code(), Some(status), "{input}");
        fs::remove_file(dir.join("done")).unwrap();
    }
    fs::remove_dir_all(dir).unwrap();
}

/// A number in front of a redirection is a descriptor, and no name of a file for the one before it.
#[test]
fn a_descriptor_is_no_file() {
    for (line, token) in [
        ("echo > 3>f", "3"),
        ("echo <<< 3>f", "3"),
        ("cat << 12<f", "12"),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_bash"))
            .args(["-n", "-c", line])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{line}: {text}");
        let wanted = format!("syntax error near unexpected token `{token}'");
        assert!(text.contains(&wanted), "{line}: {text}");
    }
}

/// What `declare -f` prints of a function is read again, and does the same. In a substitution, bash 5.2 takes the
/// parenthesis away that keeps a pattern from being a reserved word, and the space before a dash.
#[test]
fn printed_functions_do_the_same() {
    let script = br#"
f() {
    for x in $(case esac in (esac) echo first;; (b) echo second;; esac) $(case if in if) echo if;; do|done) echo loop;; esac); do
        echo "$x" "$(case $x in (esac | if) echo one ;; (*) echo other ;; esac)"
    done
    x=$(cat << -END
in $1 the first
-END
)
    echo "$x" "$(cat <<- '-E F'
	four $x
	-E F
)"
    cat << --
	two
--
}
text=$(declare -f f)
before=$(f a 2>&1)
unset -f f
eval "$text"
[ "$text" = "$(declare -f f)" ] && [ "$before" = "$(f a 2>&1)" ] && echo "$before"
"#;
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("printed-functions");
    let output = bash(&dir, script, &[]);
    fs::remove_dir_all(dir).unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert_eq!(
        text,
        "first other\nif one\nin a the first four $x\n\ttwo\n",
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
