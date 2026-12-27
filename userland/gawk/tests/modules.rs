//! Where the functions of a module keep what the original loses, or answer where it does not.
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
};

struct Folder(PathBuf);
impl Folder {
    fn new(name: &str) -> Self {
        let name = format!("gawk-modules-{name}-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn text(output: &Output) -> String {
    assert!(output.status.success(), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn a_saved_array_outlives_a_write_without_room() {
    let dir = Folder::new("room");
    let program = r#"BEGIN {
        a[1] = "old"; print writea("f", a); print writea("g", a)
        if (system("ln g h")) exit 1
    }"#;
    let gawk = env!("CARGO_BIN_EXE_gawk");
    let run = |program: &str| {
        // A file can have one block, and more is an error, as on a full disk.
        let sh = r#"trap "" XFSZ; ulimit -f 1; exec "$@""#;
        let args = ["-c", sh, "sh", gawk, "-l", "rwarray", program];
        let mut sh = Command::new("sh");
        text(&sh.current_dir(&dir.0).args(args).output().unwrap())
    };
    assert_eq!(run(program), "1\n1\n");
    // One takes the place of the file. The other has two names, and changes where it is.
    let program = r#"BEGIN {
        while (n++ < 9999) b[n] = "new"
        for (n = split("f g", files); n; n--) {
            print writea(files[n], b), ERRNO != "", writeall(files[n])
            print reada(files[n], a), length(a), a[1]
        }
        c[1] = "short"; print writea("g", c), reada("h", a), a[1]
    }"#;
    assert_eq!(run(program), "0 1 0\n1 1 old\n0 1 0\n1 1 old\n1 1 short\n");
    // No other file stays.
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 3);
}

#[test]
fn fts_answers_when_a_path_is_an_array() {
    let program = r#"BEGIN {
        paths[1] = "."; paths[2][1] = "."; tree["old"] = 1
        print fts(paths, FTS_PHYSICAL, tree), ERRNO, length(tree)
    }"#;
    let mut gawk = Command::new(env!("CARGO_BIN_EXE_gawk"));
    let output = gawk.args(["-l", "filefuncs", program]).output().unwrap();
    assert_eq!(text(&output), "-1 Invalid argument 1\n");
}
