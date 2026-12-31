//! What happens to the files around a copy. A captured case holds one input and one output.
use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
};

fn objcopy(dir: &Path, args: &[&str]) -> bool {
    let done = Command::new(env!("CARGO_BIN_EXE_objcopy"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    // A panic is not a refusal.
    assert!(matches!(done.status.code(), Some(0 | 1)), "{done:?}");
    done.status.success()
}

/// A directory with an object, `in.o`, that holds the word "data".
fn object(name: &str) -> (PathBuf, Vec<u8>) {
    let dir = std::env::temp_dir().join(format!("objcopy-{name}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("raw"), "data").unwrap();
    let words = ["-Ibinary", "-Oelf64-littleaarch64", "raw", "in.o"];
    assert!(objcopy(&dir, &words));
    let bytes = fs::read(dir.join("in.o")).unwrap();
    (dir, bytes)
}

#[test]
fn a_section_dump_never_replaces_the_object() {
    let (dir, bytes) = object("dump");
    symlink("in.o", dir.join("link")).unwrap();
    fs::hard_link(dir.join("in.o"), dir.join("twin")).unwrap();
    for (out, dest) in [
        ("./in.o", "."),
        ("link", "new"),
        ("twin", "new"),
        ("./new", "new"),
    ] {
        let option = format!("--dump-section=.data={out}");
        assert!(!objcopy(&dir, &[&option, "in.o", dest]), "{out}");
        assert_eq!(fs::read(dir.join("in.o")).unwrap(), bytes, "{out}");
        assert!(!dir.join("new").exists(), "{out}");
    }
    assert!(objcopy(&dir, &["--dump-section=.data=raw2", "in.o", "new"]));
    assert_eq!(fs::read(dir.join("raw2")).unwrap(), b"data");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn another_spelling_of_the_input_is_the_input() {
    let (dir, bytes) = object("spelling");
    fs::hard_link(dir.join("in.o"), dir.join("twin")).unwrap();
    assert!(objcopy(&dir, &["-R.data", "in.o", "./in.o"]));
    let twin = fs::read(dir.join("twin")).unwrap();
    assert!(twin.len() < bytes.len());
    assert_eq!(fs::read(dir.join("in.o")).unwrap(), twin);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_private_output_stays_private() {
    let (dir, mut bytes) = object("private");
    // An executable, as far as its header says.
    bytes[16] = 2;
    fs::write(dir.join("in"), bytes).unwrap();
    fs::write(dir.join("out"), "old").unwrap();
    for (from, before, after) in [
        ("in.o", 0o600, 0o600),
        ("in", 0o600, 0o700),
        ("in", 0o640, 0o750),
    ] {
        fs::set_permissions(dir.join("out"), fs::Permissions::from_mode(before)).unwrap();
        assert!(objcopy(&dir, &[from, "out"]));
        let mode = fs::metadata(dir.join("out")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, after, "{from} over {before:o}");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn raw_bytes_may_look_like_an_object() {
    let (dir, _) = object("magic");
    fs::write(dir.join("raw"), b"\x7fELF").unwrap();
    assert!(objcopy(&dir, &["-Ibinary", "-Obinary", "raw", "out"]));
    assert_eq!(fs::read(dir.join("out")).unwrap(), b"\x7fELF");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_format_for_any_machine_keeps_the_machine() {
    let (dir, mut bytes) = object("format");
    bytes[16] = 2;
    fs::write(dir.join("program"), &bytes).unwrap();
    // RISC-V, whose files have no format of their own here.
    bytes[18] = 243;
    fs::write(dir.join("other"), &bytes).unwrap();
    for (input, machine) in [("in.o", 183), ("program", 183), ("other", 243)] {
        for (format, class) in [("elf64-little", 2), ("elf32-little", 1)] {
            assert!(objcopy(&dir, &["-O", format, input, "out"]));
            let out = fs::read(dir.join("out")).unwrap();
            assert_eq!((out[4], out[18]), (class, machine), "{input} {format}");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn nothing_is_cut_to_32_bits() {
    let (dir, _) = object("narrow");
    let narrow = "-Oelf32-littleaarch64";
    for option in [
        "--add-symbol=big=0x100000000",
        "--change-section-address=.data=0x100000000",
        "--set-start=0x100000000",
    ] {
        assert!(!objcopy(&dir, &[narrow, option, "in.o", "out"]), "{option}");
        assert!(!dir.join("out").exists(), "{option}");
        assert!(objcopy(&dir, &[option, "in.o", "wide"]), "{option}");
    }
    assert!(objcopy(&dir, &[narrow, "in.o", "out"]));
    fs::remove_dir_all(dir).unwrap();
}
