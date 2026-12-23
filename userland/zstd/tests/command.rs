//! What the suites cannot capture: text that names this program, frames that
//! depend on the encoder and on a second file, holes in a restored file, and
//! refusals where the reference loses data.
use std::{
    fs,
    os::unix::fs::{symlink, MetadataExt},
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
    fn read(&self, name: &str) -> Vec<u8> {
        fs::read(self.0.join(name)).unwrap()
    }
    fn exists(&self, name: &str) -> bool {
        self.0.join(name).symlink_metadata().is_ok()
    }
    fn directories(&self, names: &[&str]) {
        for name in names {
            fs::create_dir(self.0.join(name)).unwrap();
        }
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

#[test]
fn a_failed_join_keeps_the_previous_output() {
    let dir = Scratch::new("join");
    dir.write("first", b"first\n");
    dir.write("result", b"earlier\n");
    let out = dir.zstd(&["-f", "-o", "result", "first", "absent"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(dir.read("result"), b"earlier\n");
    let out = dir.zstd(&["-f", "-o", "new", "absent", "first"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(!dir.exists("new"));
}

#[test]
fn removal_refuses_inputs_that_share_an_output() {
    let dir = Scratch::new("shared");
    dir.directories(&["a", "b", "out"]);
    dir.write("a/log", b"first\n");
    dir.write("b/log", b"second\n");
    let flat = ["-f", "--output-dir-flat=out", "a/log", "b/log"];
    let out = dir.zstd(&[&["--rm"], &flat[..]].concat());
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(dir.read("a/log"), b"first\n");
    assert_eq!(dir.read("b/log"), b"second\n");
    assert!(!dir.exists("out/log.zst"));
    // Without --rm nothing is lost, and the reference's warning is enough.
    let out = dir.zstd(&flat);
    assert!(out.status.success());
    assert!(String::from_utf8(out.stderr)
        .unwrap()
        .contains("Two files have same filename: log"));

    // Names that differ can restore to the same one.
    assert!(dir.zstd(&["-q", "a/log"]).status.success());
    assert!(dir.zstd(&["-q", "--format=gzip", "b/log"]).status.success());
    fs::rename(dir.0.join("b/log.gz"), dir.0.join("a/log.gz")).unwrap();
    fs::remove_file(dir.0.join("a/log")).unwrap();
    let out = dir.zstd(&["-df", "--rm", "a/log.zst", "a/log.gz"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(dir.exists("a/log.zst") && dir.exists("a/log.gz") && !dir.exists("a/log"));

    // A link hides that the outputs are one file.
    symlink("a", dir.0.join("link")).unwrap();
    let out = dir.zstd(&["-df", "--rm", "a/log.zst", "link/log.gz"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(dir.exists("a/log.zst") && dir.exists("a/log.gz") && !dir.exists("a/log"));
}

#[test]
fn removal_refuses_outputs_whose_names_the_file_system_takes_for_one() {
    let dir = Scratch::new("case");
    dir.directories(&["a", "b", "out", "probe"]);
    for (one, other) in [("log", "LOG"), ("caf\u{e9}", "cafe\u{301}")] {
        dir.write(&format!("probe/{one}"), b"");
        let same = dir.exists(&format!("probe/{other}"));
        let (one, other) = (format!("a/{one}"), format!("b/{other}"));
        dir.write(&one, b"first\n");
        dir.write(&other, b"second\n");
        let out = dir.zstd(&["-f", "--rm", "--output-dir-flat=out", &one, &other]);
        assert_eq!(out.status.success(), !same);
        assert_eq!(dir.exists(&one) && dir.exists(&other), same);
        let made = fs::read_dir(dir.0.join("out")).unwrap().count();
        assert_eq!(made, if same { 0 } else { 2 });
        fs::remove_dir_all(dir.0.join("out")).unwrap();
        dir.directories(&["out"]);
    }
}

#[test]
fn removal_keeps_an_input_that_an_output_would_replace() {
    let dir = Scratch::new("pending");
    dir.write("log", b"today\n");
    dir.write("log.zst", b"yesterday\n");
    symlink("log.zst", dir.0.join("link")).unwrap();
    for later in ["log.zst", "./log.zst", "link"] {
        let out = dir.zstd(&["-f", "--rm", "log", later]);
        assert_eq!(out.status.code(), Some(1), "{later}");
        assert_eq!(dir.read("log"), b"today\n");
        assert_eq!(dir.read("log.zst"), b"yesterday\n");
        assert!(!dir.exists("log.zst.zst") && !dir.exists("link.zst"));
    }
    // An input that is done has left its name free.
    assert!(dir.zstd(&["-f", "--rm", "log.zst", "log"]).status.success());
    assert_eq!(dir.zstd(&["-dc", "log.zst"]).stdout, b"today\n");
    assert_eq!(dir.zstd(&["-dc", "log.zst.zst"]).stdout, b"yesterday\n");
    // One that failed has not.
    dir.write("log.zst", b"damaged\n");
    let out = dir.zstd(&["-df", "--rm", "log.zst", "log.zst.zst"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(dir.read("log.zst"), b"damaged\n");
    assert!(dir.exists("log.zst.zst"));
}

#[test]
fn mirrored_outputs_stay_in_the_chosen_directory() {
    let dir = Scratch::new("mirror");
    dir.directories(&["d", "d/e", "other", "real"]);
    dir.write("d/name", b"first\n");
    dir.write("d/e/name", b"second\n");
    symlink("real", dir.0.join("out")).unwrap();
    symlink("../other", dir.0.join("real/d")).unwrap();
    let args = [
        "-f",
        "--rm",
        "--output-dir-mirror=out",
        "d/name",
        "d/e/name",
    ];
    assert_eq!(dir.zstd(&args).status.code(), Some(1));
    assert_eq!(fs::read_dir(dir.0.join("other")).unwrap().count(), 0);
    assert!(dir.exists("d/name") && dir.exists("d/e/name"));

    // The chosen directory can be a link itself.
    fs::remove_file(dir.0.join("real/d")).unwrap();
    assert!(dir.zstd(&args).status.success());
    assert!(dir.exists("real/d/name.zst") && dir.exists("real/d/e/name.zst"));
}

#[test]
fn an_output_directory_does_not_lead_to_a_device() {
    let dir = Scratch::new("device");
    dir.directories(&["out"]);
    dir.write("name", b"first\n");
    symlink("/dev/null", dir.0.join("out/name.zst")).unwrap();
    let args = ["-f", "--rm", "--output-dir-flat", "out", "name"];
    assert!(dir.zstd(&args).status.success());
    assert_eq!(dir.zstd(&["-dc", "out/name.zst"]).stdout, b"first\n");
}

#[test]
fn a_number_apart_from_its_option_is_refused() {
    let dir = Scratch::new("apart");
    dir.write("2", b"first\n");
    dir.write("data", b"second\n");
    for option in ["-T", "-B", "-M", "-qT"] {
        let out = dir.zstd(&["--rm", option, "2", "data"]);
        assert_eq!(out.status.code(), Some(1), "{option}");
        assert!(dir.exists("2") && dir.exists("data"), "{option}");
        assert!(!dir.exists("2.zst") && !dir.exists("data.zst"), "{option}");
    }
    assert!(dir
        .zstd(&["-q", "-T2", "-B1M", "-M8M", "data"])
        .status
        .success());
}

#[test]
fn help_and_version_name_the_command() {
    let dir = Scratch::new("about");
    let text = |args: &[&str]| {
        let out = dir.zstd(args);
        assert!(out.status.success() && out.stderr.is_empty());
        String::from_utf8(out.stdout).unwrap()
    };
    for option in ["-h", "-H", "--help"] {
        assert_eq!(text(&[option]), include_str!("help.txt"));
    }
    let version = env!("CARGO_PKG_VERSION");
    for option in ["-V", "--version"] {
        assert_eq!(text(&[option]), format!("zstd (Wonderland) {version}\n"));
    }
    // Scripts read the number alone.
    assert_eq!(text(&["-q", "-V"]), format!("{version}\n"));
}
