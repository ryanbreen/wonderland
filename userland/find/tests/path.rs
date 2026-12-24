use std::process::Command;

/// bcapture and breplay set PATH themselves, so what findutils 4.10.0 of Debian 13
/// does with these values is here and not in the suite.
#[test]
fn local_commands_need_an_absolute_path() {
    let root = std::env::temp_dir().join(format!("find-path-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    for (action, path, found) in [
        ("-execdir", "", "The current directory is"),
        ("-okdir", "", "The current directory is"),
        ("-execdir", ":", "The current directory is"),
        ("-execdir", "/usr/bin:", "The current directory is"),
        ("-okdir", "/usr/bin:bin", "The relative path ‘bin’ is"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_find"))
            .current_dir(&root)
            .env("PATH", path)
            .env("LC_ALL", "C.UTF-8")
            .args([".", action, "/bin/echo", "ran", ";"])
            .output()
            .unwrap();
        let error = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(1), "{action} {path:?}: {error}");
        assert_eq!(output.stdout, b"", "{action} {path:?}");
        let start = format!(
            "find: {found} included in the PATH environment variable, which is insecure in \
             combination with the {action} action of find.  Please remove "
        );
        assert!(error.starts_with(&start), "{action} {path:?}: {error}");
    }
    std::fs::remove_dir(root).unwrap();
}
