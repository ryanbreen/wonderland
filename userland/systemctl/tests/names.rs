//! Below --root a name stands for what the init there takes it for, whichever verb asks.
use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::Command,
};

fn systemctl(root: &Path, words: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_systemctl"))
        .arg("--root")
        .arg(root)
        .args(words)
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn a_file_goes_before_another_name_of_a_service() {
    let root: PathBuf = Path::new(env!("CARGO_TARGET_TMPDIR")).join("names");
    let _ = fs::remove_dir_all(&root);
    let units = root.join("etc/systemd/system");
    fs::create_dir_all(&units).unwrap();
    fs::create_dir_all(root.join("etc/breenix")).unwrap();
    let table = "[ntp]\ncommand = /usr/sbin/ntpd\n\n[cron]\ncommand = /usr/sbin/crond\n\n[web]\ncommand = /usr/sbin/web\n";
    fs::write(root.join("etc/breenix/services"), table).unwrap();
    let file = "[Service]\nExecStart=/usr/sbin/x\n[Install]\nWantedBy=multi-user.target\n";
    for name in ["chrony", "web"] {
        fs::write(units.join(format!("{name}.service")), file).unwrap();
    }
    symlink("/dev/null", units.join("cron.service")).unwrap();

    // The file, another name of the masked one, the name in the table, and a service without a file.
    let states = |root| systemctl(root, &["is-enabled", "chrony", "crond", "web", "ntp"]);
    assert_eq!(states(&root), "disabled\nmasked\nenabled\nenabled\n");
    systemctl(&root, &["enable", "chrony"]);
    assert_eq!(states(&root), "enabled\nmasked\nenabled\nenabled\n");
    assert!(units
        .join("multi-user.target.wants/chrony.service")
        .is_symlink());
    systemctl(&root, &["disable", "web"]);
    assert_eq!(states(&root), "enabled\nmasked\ndisabled\nenabled\n");
    let disabled = fs::read_to_string(root.join("etc/breenix/disabled")).unwrap();
    assert_eq!(disabled.trim(), "web");

    let list = systemctl(&root, &["list-unit-files", "--no-legend"]);
    let state = |unit: &str| -> Vec<_> {
        let rows = list.lines().map(|row| row.split_whitespace());
        let mut found = Vec::new();
        for mut row in rows {
            if row.next() == Some(unit) {
                found.extend(row.next());
            }
        }
        found
    };
    assert_eq!(state("chrony.service"), ["enabled"], "{list}");
    assert_eq!(state("cron.service"), ["masked"], "{list}");
    assert_eq!(state("ntp.service"), ["enabled"], "{list}");
    fs::remove_dir_all(&root).unwrap();
}
