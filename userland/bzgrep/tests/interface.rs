//! What bzgrep 1.0.8 gets wrong or bcapture does not record: names that a
//! shell would split or run, detached option values, damaged data, and the
//! answer to a missing pattern.
use std::{
    ffi::OsStr,
    fs,
    os::unix::ffi::OsStrExt,
    path::PathBuf,
    process::{Command, Output},
};

/// alpha, bravo, and charlie, one to a line.
const LINES: &[u8] = include_bytes!("../suite/inputs/stdin.in");

struct Dir(PathBuf);
impl Dir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("bzgrep-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn put(&self, name: &[u8], data: &[u8]) {
        fs::write(self.0.join(OsStr::from_bytes(name)), data).unwrap();
    }
    fn run(&self, args: &[&[u8]]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_bzgrep"))
            .env_remove("GREP")
            .args(args.iter().map(|arg| OsStr::from_bytes(arg)))
            .current_dir(&self.0)
            .output()
            .unwrap()
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn file_names_are_data() {
    let dir = Dir::new("names");
    let names: [&[u8]; 4] = [
        b"a\nw pwned\n;echo x >pwned;.bz2",
        b"b|$(echo x >pwned)&\\%s'\".bz2",
        b"sp  ace",
        b"-n",
    ];
    for name in names {
        dir.put(name, LINES);
        let out = dir.run(&[b"-H", b"bravo", b"--", name]);
        assert_eq!(out.stdout, [name, b":bravo\n"].concat());
        assert_eq!(out.stderr, b"");
        assert_eq!(out.status.code(), Some(0));
    }
    assert!(!dir.0.join("pwned").exists());
}

#[test]
fn detached_values_and_several_patterns() {
    let dir = Dir::new("values");
    dir.put(b"a.bz2", LINES);
    let out = dir.run(&[
        b"a.bz2",
        b"-e",
        b"alpha",
        b"--regexp",
        b"charlie",
        b"-A",
        b"1",
    ]);
    assert_eq!(out.stdout, b"alpha\nbravo\ncharlie\n");
    // An empty pattern matches every line, and -- ends the options.
    let out = dir.run(&[b"-c", b"--", b"", b"a.bz2"]);
    assert_eq!(out.stdout, b"3\n");
}

#[test]
fn damaged_data_is_trouble() {
    let dir = Dir::new("damaged");
    dir.put(b"cut.bz2", &LINES[..30]);
    let out = dir.run(&[b"alpha", b"cut.bz2"]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(
        out.stderr,
        b"bzip2: cut.bz2: Compressed file ends unexpectedly\n"
    );
}

#[test]
fn missing_pattern_gets_the_usage() {
    let out = Dir::new("usage").run(&[]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(
        out.stdout,
        b"grep through bzip2 files\nusage: bzgrep [grep_options] pattern [files]\n"
    );
}
