//! What the suites cannot capture: text that names this program, frames that
//! depend on the encoder and on a second file, and holes in a restored file.
use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::PathBuf,
    process::{Command, Output},
};

struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("zstd-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn zstd(&self, args: &[&str]) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_zstd"));
        cmd.env_remove("ZSTD_CLEVEL").env_remove("ZSTD_NBTHREADS");
        cmd.args(args).current_dir(&self.0).output().unwrap()
    }
    fn write(&self, name: &str, data: &[u8]) {
        fs::write(self.0.join(name), data).unwrap();
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn numbered(lines: std::ops::Range<u32>) -> Vec<u8> {
    let line = |n: u32| {
        format!(
            "line {n} of the sample, {}\n",
            n.wrapping_mul(2654435761) >> 7
        )
    };
    lines.map(line).collect::<String>().into_bytes()
}

#[test]
fn a_verbose_listing_describes_each_file() {
    let dir = Scratch::new("list");
    dir.write("text", b"Three\nfour\nTHREE\n");
    assert!(dir.zstd(&["-q", "text"]).status.success());
    let out = dir.zstd(&["-lv", "text.zst"]);
    // zstd 1.5.7 prints the same after a line with its own version.
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "text.zst \n# Zstandard Frames: 1\nDictID: 0\nWindow Size: 17 B (17 B)\n\
         Compressed Size: 30 B (30 B)\nDecompressed Size: 17 B (17 B)\nRatio: 0.5667\n\
         Check: XXH64 5fefd3ab\n\n"
    );
}

#[test]
fn an_older_version_makes_a_small_patch() {
    let dir = Scratch::new("patch");
    let old = numbered(0..60_000);
    let new = [&old[..700_000], b"a new line\n", &old[700_000..]].concat();
    dir.write("old", &old);
    dir.write("new", &new);
    for option in ["--patch-from=old", "-Dold"] {
        // -D takes the next argument.
        let with: Vec<&str> = match option {
            "-Dold" => vec!["-D", "old", "--long"],
            _ => vec![option],
        };
        let args = [&["-q", "-f", "new", "-o", "patch"], &with[..]].concat();
        assert!(dir.zstd(&args).status.success());
        assert!(
            fs::metadata(dir.0.join("patch")).unwrap().len() < 5000,
            "{option}"
        );
        assert!(dir.zstd(&[&["-dc", "patch"], &with[..]].concat()).stdout == new);
        assert_eq!(dir.zstd(&["-dc", "patch"]).status.code(), Some(1));
    }
}

#[test]
fn zeros_become_holes_unless_told_otherwise() {
    let dir = Scratch::new("sparse");
    let size = 40 << 20;
    let mut data = vec![0; size];
    data[0] = 1;
    data[size - 1] = 1;
    dir.write("data", &data);
    assert!(dir.zstd(&["-q", "data"]).status.success());
    for (option, holes) in [("--sparse", true), ("--no-sparse", false)] {
        assert!(dir.zstd(&["-dqf", option, "data.zst"]).status.success());
        let stored = fs::metadata(dir.0.join("data")).unwrap().blocks() * 512;
        assert_eq!(stored < size as u64 / 2, holes, "{option} {stored}");
        assert!(fs::read(dir.0.join("data")).unwrap() == data);
    }
}

#[test]
fn a_bad_option_is_followed_by_help_unless_quiet() {
    let dir = Scratch::new("usage");
    let text = |args: &[&str]| String::from_utf8(dir.zstd(args).stderr).unwrap();
    assert!(text(&["--nosuch"]).starts_with("Incorrect parameter: --nosuch \nUsage: zstd "));
    assert_eq!(
        text(&["-q", "--nosuch"]),
        "Incorrect parameter: --nosuch \n"
    );
}
