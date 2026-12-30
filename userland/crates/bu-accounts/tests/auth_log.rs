//! The auth log on a system that does not install one, as Debian no longer does.
use bu_accounts::{log, log_or_say, session::Record};
use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::PathBuf,
};

struct Root(PathBuf);
impl Root {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("bu-auth-{name}-{}", std::process::id()));
        fs::create_dir_all(path.join("var/log")).unwrap();
        Self(path)
    }
    fn file(&self) -> PathBuf {
        self.0.join("var/log/auth.log")
    }
    fn log(&self, target: &str) -> Result<(), String> {
        log(&self.0, &record(target))
    }
    fn mode(&self) -> u32 {
        fs::metadata(self.file()).unwrap().permissions().mode() & 0o7777
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn record(target: &str) -> Record<'_> {
    Record {
        program: "su",
        user: "ua",
        target,
        tty: "-",
        refused: None,
        cmd: "",
    }
}

#[test]
fn a_missing_log_is_created_whatever_the_umask_is() {
    let root = Root::new("missing");
    let old = bu_sys::replace_umask(0o077);
    let first = root.log("root");
    bu_sys::replace_umask(old);
    // Neither the log nor /dev/kmsg was there.
    assert_eq!(first, Ok(()));
    assert_eq!(root.mode(), 0o640);
    root.log("ub").unwrap();
    let text = fs::read_to_string(root.file()).unwrap();
    let targets: Vec<_> = text
        .lines()
        .map(|line| line.split(' ').nth(3).unwrap())
        .collect();
    assert_eq!(targets, ["target=root", "target=ub"]);
}

#[test]
fn an_unsafe_log_is_named_and_left_alone() {
    let root = Root::new("unsafe");
    let refused = |root: &Root| {
        let why = root.log("root").unwrap_err();
        assert!(why.starts_with(root.file().to_str().unwrap()), "{why}");
    };
    fs::write(root.file(), "").unwrap();
    for (mode, safe) in [(0o644, false), (0o660, false), (0o600, true)] {
        fs::set_permissions(root.file(), fs::Permissions::from_mode(mode)).unwrap();
        if safe {
            root.log("root").unwrap();
        } else {
            refused(&root);
            assert_eq!(fs::read(root.file()).unwrap(), b"");
        }
        assert_eq!(root.mode(), mode);
    }
    // A link that leads nowhere does not make the file it names.
    let elsewhere = root.0.join("elsewhere");
    fs::remove_file(root.file()).unwrap();
    symlink(&elsewhere, root.file()).unwrap();
    refused(&root);
    assert!(!elsewhere.exists());
}

/// The caller hears whether /dev/kmsg has the record that the file does not take.
#[test]
fn a_record_that_the_log_does_not_take_goes_elsewhere() {
    let root = Root::new("elsewhere");
    fs::write(root.file(), "").unwrap();
    fs::set_permissions(root.file(), fs::Permissions::from_mode(0o666)).unwrap();
    let missed = log_or_say(&root.0, &record("root")).unwrap_err();
    assert!(!missed.kept && missed.line.contains(" target=root "));
    assert!(missed.line.ends_with('\n'), "{}", missed.line);
    fs::create_dir(root.0.join("dev")).unwrap();
    fs::write(root.0.join("dev/kmsg"), "").unwrap();
    let missed = log_or_say(&root.0, &record("ub")).unwrap_err();
    assert!(missed.kept && missed.why.contains("/auth.log: "));
    let kept = fs::read_to_string(root.0.join("dev/kmsg")).unwrap();
    assert_eq!(kept, missed.line);
}
