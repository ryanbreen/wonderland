//! An archive names its owner by name and by number, and the name counts where
//! this system has it (tar(5)).
use std::{fs, process::Command};

#[test]
fn a_known_name_beats_another_systems_number() {
    let folder = std::env::temp_dir().join(format!("tar-owner-{}", std::process::id()));
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("f"), "x").unwrap();
    let id = Command::new("id").arg("-un").output().unwrap().stdout;
    let user = String::from_utf8(id).unwrap().trim_end().to_owned();
    let tar = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_tar")).current_dir(&folder).args(args).output().unwrap();
        (output.status.success(), String::from_utf8(output.stdout).unwrap())
    };
    assert!(tar(&["-cf", "known", &format!("--owner={user}:4242"), "f"]).0);
    assert_eq!(tar(&["-df", "known"]), (true, String::new()));
    assert!(tar(&["-cf", "unknown", "--owner=no-such-user:4242", "f"]).0);
    assert_eq!(tar(&["-df", "unknown"]), (false, "f: Uid differs\n".into()));
    fs::remove_dir_all(&folder).unwrap();
}
