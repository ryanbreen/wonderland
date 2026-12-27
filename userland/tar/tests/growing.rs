//! What -A, -r, and -u leave alone in an archive that they add nothing to.
use std::{fs, path::Path, process::Command, process::Output};

fn tar(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tar"))
        .current_dir(dir)
        .env("LC_ALL", "C")
        .args(args)
        .output()
        .unwrap()
}

/// Another archive can follow the end marker. GNU tar writes its end marker again, over that.
#[test]
fn nothing_added_changes_nothing() {
    let dir = std::env::temp_dir().join(format!("tar-growing-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    for name in ["one", "two"] {
        fs::write(dir.join(name), name).unwrap();
        let archive = format!("{name}.tar");
        assert!(tar(&dir, &["-b1", "-cf", &archive, name]).status.success());
    }
    let read = |name: &str| fs::read(dir.join(name)).unwrap();
    let (one, two, zeros) = (read("one.tar"), read("two.tar"), vec![0; 10240]);
    fs::write(dir.join("zeros"), &zeros).unwrap();
    fs::write(dir.join("junk"), "no archive\n".repeat(100)).unwrap();
    let archives = [
        [&one[..], &two].concat(),
        // The first archive is empty.
        [&zeros[..1024], &two].concat(),
        [&one[..], b"no archive"].concat(),
        // It has no padding, or no end marker.
        one.clone(),
        one[..1024].to_vec(),
    ];
    let global = "--pax-option=globexthdr.name=g,comment=x";
    let commands: [(&[&str], i32); 9] = [
        (&["-Af", "a", "lost"], 2),
        (&["-Af", "a", "lost", "junk"], 2),
        (&["-Af", "a"], 0),
        (&["-Af", "a", "zeros"], 0),
        (&["-rf", "a", "lost"], 2),
        (&["-b1", "-rf", "a", "lost"], 2),
        (&["-rf", "a", "--format=pax", global, "lost"], 2),
        (&["-rf", "a", "-T", "/dev/null"], 0),
        (&["-uf", "a", "lost"], 2),
    ];
    for (i, archive) in archives.iter().enumerate() {
        for (args, status) in &commands {
            fs::write(dir.join("a"), archive).unwrap();
            let out = tar(&dir, args);
            assert_eq!(out.status.code(), Some(*status), "{i} {args:?} {out:?}");
            assert!(read("a") == *archive, "{i} {args:?} changed the archive");
        }
    }
    // A member that is no newer is not added either.
    fs::write(dir.join("a"), &archives[0]).unwrap();
    assert!(tar(&dir, &["-uf", "a", "one"]).status.success());
    assert!(read("a") == archives[0]);

    // What can be added goes over the end marker, and an empty file becomes an archive.
    let out = tar(&dir, &["-Af", "a", "lost", "two.tar"]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(tar(&dir, &["-tf", "a"]).stdout, b"one\ntwo\n");
    fs::write(dir.join("a"), b"").unwrap();
    assert_eq!(tar(&dir, &["-rf", "a", "lost"]).status.code(), Some(2));
    assert!(read("a") == zeros);

    // The totals of an archive that is not changed because it is damaged are of what was
    // written, and not of what was read.
    fs::write(dir.join("a"), [&one[..1024], &[b'x'; 512]].concat()).unwrap();
    let out = tar(&dir, &["-rf", "a", "--totals", "two"]);
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(out.status.code(), Some(2));
    let text = String::from_utf8(out.stderr).unwrap();
    assert!(text.contains("Total bytes written: 0 ("), "{text}");
}
