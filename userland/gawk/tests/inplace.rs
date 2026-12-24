//! Where the original's editing in place loses a file or its old contents, and
//! ours does not, and what needs a shell. The suite has the rest.
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
};

/// A folder with a file a of two lines and a file b of one.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let name = format!("gawk-edit-{name}-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("a"), "1\n2\n").unwrap();
        fs::write(dir.join("b"), "3\n").unwrap();
        Self(dir)
    }
    fn run(&self, args: &[&str]) -> Output {
        let mut gawk = Command::new(env!("CARGO_BIN_EXE_gawk"));
        gawk.current_dir(&self.0).args(args).output().unwrap()
    }
    /// Run the program, and return its output.
    fn edit(&self, args: &[&str]) -> String {
        let result = self.run(args);
        assert!(result.status.success(), "{result:?}");
        assert_eq!(String::from_utf8_lossy(&result.stderr), "");
        String::from_utf8(result.stdout).unwrap()
    }
    /// Each file and its contents.
    fn files(&self) -> Vec<(String, String)> {
        let mut all: Vec<_> = fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .map(|path| (name(&path), fs::read_to_string(&path).unwrap()))
            .collect();
        all.sort();
        all
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn name(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().into_owned()
}

fn owned(files: &[(&str, &str)]) -> Vec<(String, String)> {
    let owned = |&(name, text): &(&str, &str)| (name.to_owned(), text.to_owned());
    files.iter().map(owned).collect()
}

#[test]
fn a_file_that_beginfile_leaves_stays_as_it_is() {
    let dir = Folder::new("leave");
    let out = dir.edit(&[
        "-i",
        "inplace",
        r#"BEGINFILE {if (FILENAME == "a") nextfile} {print $1 "x"} ENDFILE {print "end"}"#,
        "a",
        "b",
    ]);
    assert_eq!(out, "end\n");
    assert_eq!(dir.files(), owned(&[("a", "1\n2\n"), ("b", "3x\nend\n")]));
    // An exit there leaves the file too, but one that has new contents gets them.
    dir.edit(&["-i", "inplace", "BEGINFILE {exit}", "a"]);
    dir.edit(&["-i", "inplace", r#"BEGINFILE {print "new"; nextfile}"#, "b"]);
    assert_eq!(dir.files(), owned(&[("a", "1\n2\n"), ("b", "new\n")]));
}

#[test]
fn a_file_that_cannot_be_read_stays_as_it_is() {
    let dir = Folder::new("unreadable");
    let locked = dir.0.join("a");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0)).unwrap();
    // Root can read it all the same.
    if fs::read(&locked).is_ok() {
        return;
    }
    let program = r#"BEGINFILE {if (ERRNO) {print "left"; nextfile}} {print $1 "x"}"#;
    let out = dir.edit(&["-i", "inplace", program, "a", "b"]);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(out, "left\n");
    assert_eq!(dir.files(), owned(&[("a", "1\n2\n"), ("b", "3x\n")]));
}

#[test]
fn the_first_old_file_of_a_run_is_kept() {
    let dir = Folder::new("twice");
    fs::write(dir.0.join("a.old"), "from an earlier run\n").unwrap();
    let suffix = "inplace::suffix=.old";
    dir.edit(&["-i", "inplace", "-v", suffix, r#"{print $1 "x"}"#, "a", "a"]);
    assert_eq!(
        dir.files(),
        owned(&[("a", "1x\n2x\n"), ("a.old", "1\n2\n"), ("b", "3\n")])
    );
}

#[test]
fn a_suffix_holds_for_the_file_in_front_of_an_assignment() {
    let dir = Folder::new("suffix");
    let program = r#"{print $1 "x"}"#;
    let (on, off) = ("inplace::suffix=0", "inplace::suffix=");
    dir.edit(&["-i", "inplace", program, on, "a", off, "b"]);
    assert_eq!(
        dir.files(),
        owned(&[("a", "1x\n2x\n"), ("a0", "1\n2\n"), ("b", "3x\n")])
    );
}

#[test]
fn enable_can_be_set_before_the_program_starts() {
    let dir = Folder::new("enable");
    let out = dir.edit(&["-i", "inplace", "-v", "inplace::enable=0", "1", "a"]);
    assert_eq!(out, "1\n2\n");
    let start = "BEGIN {inplace::enable = 0}";
    let out = dir.edit(&["-e", start, "-i", "inplace", "-e", "{print 0}", "b"]);
    assert_eq!(out, "0\n");
    assert_eq!(dir.files(), owned(&[("a", "1\n2\n"), ("b", "3\n")]));
}

#[test]
fn the_file_that_is_read_is_the_one_that_changes() {
    let dir = Folder::new("name");
    let rename = r#"BEGINFILE {FILENAME = "b"}"#;
    dir.edit(&["-e", rename, "-i", "inplace", "-e", "{print 0}", "a"]);
    assert_eq!(dir.files(), owned(&[("a", "0\n0\n"), ("b", "3\n")]));
}

#[test]
fn nothing_is_left_when_the_new_file_cannot_replace_the_old_one() {
    let dir = Folder::new("backup");
    fs::create_dir(dir.0.join("a.old")).unwrap();
    let result = dir.run(&[
        "-i",
        "inplace",
        "-v",
        "inplace::suffix=.old",
        "{print 0}",
        "a",
    ]);
    assert_eq!(result.status.code(), Some(2));
    let error = String::from_utf8(result.stderr).unwrap();
    assert!(
        error.contains("inplace::end: link(`a', `a.old') failed"),
        "{error}"
    );
    fs::remove_dir(dir.0.join("a.old")).unwrap();
    assert_eq!(dir.files(), owned(&[("a", "1\n2\n"), ("b", "3\n")]));
}

#[test]
fn a_printed_program_edits_the_same_way() {
    let program = [
        "-e",
        r#"BEGINFILE {print "front"} END {print "last"}"#,
        "-i",
        "inplace",
        "-e",
        r#"BEGINFILE {print "behind"} {print $1 "x"} END {print "end"}"#,
    ];
    let first = Folder::new("source");
    let text = first.edit(&[&["-o-"], &program[..]].concat());
    fs::write(first.0.join("c"), text).unwrap();
    let out = first.edit(&["-f", "c", "a", "b"]);
    fs::remove_file(first.0.join("c")).unwrap();
    let second = Folder::new("printed");
    assert_eq!(second.edit(&[&program[..], &["a", "b"]].concat()), out);
    assert_eq!(out, "front\nend\n");
    assert_eq!(second.files(), first.files());
    let edited = [
        ("a", "behind\n1x\n2x\nfront\n"),
        ("b", "behind\n3x\nlast\n"),
    ];
    assert_eq!(first.files(), owned(&edited));
}

#[test]
fn commands_print_to_the_new_file_too() {
    let dir = Folder::new("commands");
    let program = r#"{print $1; system("echo command"); print $1 | "cat"; close("cat")}"#;
    assert_eq!(dir.edit(&["-i", "inplace", program, "b"]), "");
    assert_eq!(
        dir.files(),
        owned(&[("a", "1\n2\n"), ("b", "3\ncommand\n3\n")])
    );
}
