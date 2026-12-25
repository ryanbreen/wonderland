//! mkdir below a directory with a default access control list.
use bu_acl::Acl;
use std::{fs, os::unix::fs::PermissionsExt, process::Command};

/// GNU mkdir 9.7 in the Debian 13 capture image gives the same modes. A system without
/// these lists still shows what the umask does.
#[test]
fn the_umask_does_not_narrow_a_default_list() {
    let dir = std::env::temp_dir().join(format!("mkdir-list-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let list = Acl::from_mode(0o770).encode();
    let listed = bu_sys::acl::set(&dir, true, true, &list).is_ok();
    let mut found = Vec::new();
    for (args, with, without) in [
        (&["a"][..], 0o770, 0o700),
        (&["-p", "b/c"], 0o770, 0o700),
        (&["-m", "755", "d"], 0o755, 0o755),
        (&["-m", "go-w", "e"], 0o750, 0o755),
    ] {
        let status = Command::new("/bin/sh")
            .args(["-c", "umask 077; exec \"$0\" \"$@\""])
            .arg(env!("CARGO_BIN_EXE_mkdir"))
            .args(args)
            .current_dir(&dir)
            .status()
            .unwrap();
        assert!(status.success());
        let made = std::path::Path::new(args[args.len() - 1]);
        for path in made.ancestors().filter(|p| !p.as_os_str().is_empty()) {
            let mode = fs::metadata(dir.join(path)).unwrap().permissions().mode() & 0o7777;
            found.push((path, mode, if listed { with } else { without }));
        }
    }
    fs::remove_dir_all(dir).unwrap();
    for (path, mode, expected) in found {
        assert_eq!(mode, expected, "{}: {mode:o}", path.display());
    }
}
