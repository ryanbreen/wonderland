use std::{fs, process::Command};
#[test]
fn forward_does_not_insert_created_file_twice() {
    let root = std::env::temp_dir().join(format!("patch-new-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::write(root.join("f"), b"saved\n").unwrap();
    fs::write(
        root.join("delta"),
        b"--- /dev/null\n+++ b/f\n@@ -0,0 +1 @@\n+saved\n",
    )
    .unwrap();
    let status = Command::new(env!("CARGO_BIN_EXE_patch"))
        .current_dir(&root)
        .args(["-N", "-p1", "-i", "delta"])
        .output()
        .unwrap()
        .status;
    assert_eq!(fs::read(root.join("f")).unwrap(), b"saved\n");
    assert_eq!(status.code(), Some(1));
    fs::remove_dir_all(root).unwrap();
}
#[test]
fn partial_git_patch_and_backup() {
    let root = std::env::temp_dir().join(format!("patch-files-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::write(root.join("f"), b"one\ntwo\n").unwrap();
    fs::write(root.join("change"),b"diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1 +1 @@\n-one\n+changed\n@@ -2 +2 @@\n-wrong\n+new\n").unwrap();
    let run = |extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_patch"))
            .current_dir(&root)
            .args(["-p1", "-f", "-b", "-Vnumbered", "-i", "change"])
            .args(extra)
            .output()
            .unwrap()
            .status
            .code()
    };
    assert_eq!(run(&["--dry-run"]), Some(1));
    assert_eq!(fs::read_dir(&root).unwrap().count(), 2);
    assert_eq!(run(&[]), Some(1));
    assert_eq!(fs::read(root.join("f.~1~")).unwrap(), b"one\ntwo\n");
    assert_eq!(fs::read(root.join("f")).unwrap(), b"changed\ntwo\n");
    assert_eq!(
        fs::read(root.join("f.rej")).unwrap(),
        b"--- f\n+++ f\n@@ -2 +2 @@\n-wrong\n+new\n"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn git_metadata_between_edits() {
    let root = std::env::temp_dir().join(format!("patch-meta-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let edit = |f: &str| {
        format!("diff --git a/{f} b/{f}\n--- a/{f}\n+++ b/{f}\n@@ -1 +1 @@\n-old\n+new\n")
    };
    for mode in [
        "new file mode 120000",
        "new file mode 100644",
        "deleted file mode 100644",
    ] {
        for f in ["f", "z"] {
            fs::write(root.join(f), "old\n").unwrap();
        }
        fs::write(
            root.join("delta"),
            format!(
                "{}diff --git a/pkg/empty b/pkg/empty\n{mode}\n{}",
                edit("f"),
                edit("z")
            ),
        )
        .unwrap();
        let r = Command::new(env!("CARGO_BIN_EXE_patch"))
            .current_dir(&root)
            .args(["-p1", "-i", "delta"])
            .output()
            .unwrap();
        let unsupported = mode.ends_with("120000");
        for f in ["f", "z"] {
            assert_eq!(
                fs::read_to_string(root.join(f)).unwrap(),
                if unsupported { "old\n" } else { "new\n" }
            );
        }
        assert_eq!(r.status.code(), Some(if unsupported { 2 } else { 0 }));
        assert_eq!(
            root.join("pkg/empty").exists(),
            mode == "new file mode 100644"
        );
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn merge_with_context() {
    let root = std::env::temp_dir().join(format!("patch-context-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::write(
        root.join("delta"),
        b"--- f\n+++ f\n@@ -1,3 +1,3 @@\n a\n-x\n+y\n c\n",
    )
    .unwrap();
    for (flag, expected) in [
        ("--merge", "a\n<<<<<<<\nb\n=======\ny\n>>>>>>>\nc\n"),
        (
            "--merge=diff3",
            "a\n<<<<<<<\nb\n|||||||\nx\n=======\ny\n>>>>>>>\nc\n",
        ),
        ("--merge=foo", "a\nb\nc\n"),
    ] {
        fs::write(root.join("f"), "a\nb\nc\n").unwrap();
        let r = Command::new(env!("CARGO_BIN_EXE_patch"))
            .current_dir(&root)
            .args([flag, "-i", "delta"])
            .output()
            .unwrap();
        assert_eq!(fs::read_to_string(root.join("f")).unwrap(), expected);
        assert_eq!(
            r.status.code(),
            Some(if flag.ends_with("foo") { 2 } else { 1 })
        );
    }
    fs::remove_dir_all(root).unwrap();
}

/// The reference leaves an older output empty in all runs but the last.
#[test]
fn an_output_that_stays() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let root = std::env::temp_dir().join(format!("patch-output-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let edit = |f: &str| format!("--- {f}\n+++ {f}\n@@ -1 +1 @@\n-old\n+new\n");
    let run = |delta: &str, args: &[&str]| {
        fs::write(root.join("delta"), delta).unwrap();
        for f in ["f", "h", "kept"] {
            let _ = fs::remove_file(root.join(f));
            fs::write(root.join(f), "old\n").unwrap();
        }
        fs::set_permissions(root.join("f"), fs::Permissions::from_mode(0o444)).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_patch"))
            .current_dir(&root)
            .args(["-f", "-i", "delta"])
            .args(args)
            .output()
            .unwrap();
        let read = |f: &str| fs::read_to_string(root.join(f)).unwrap();
        (out.status.code(), read("f"), read("h"), read("kept"))
    };
    symlink("h", root.join("l")).unwrap();
    let text = |s: &str| s.to_owned();
    let all_old = |status| (Some(status), text("old\n"), text("old\n"), text("old\n"));
    let absent = edit("absent");
    // The output is the file whose patch is refused, or what its link names.
    assert_eq!(run(&edit("l"), &["-o", "h"]), all_old(1));
    assert_eq!(run(&edit("l"), &["-o", "l"]), all_old(1));
    // No file was read.
    assert_eq!(run(&absent, &["-o", "kept"]), all_old(1));
    // A read-only file is only read when the output is another. (patch 2.7.6 refused it.)
    let refuse = ["--read-only=fail", "-o", "kept"];
    let expected = (Some(0), text("old\n"), text("old\n"), text("new\n"));
    assert_eq!(run(&edit("f"), &refuse), expected);
    // The file that the command line names is not there. The reference returns 0 for a
    // change of the mode alone.
    let mode = "diff --git a/f b/f\nold mode 100644\nnew mode 100755\n";
    let gone = "diff --git a/f b/f\ndeleted file mode 100644\n";
    for delta in [mode, gone, &edit("f")] {
        assert_eq!(run(delta, &["-o", "kept", "absent"]), all_old(1), "{delta}");
    }
    // Another file's text does not replace a file whose own patch was refused.
    let both = edit("h") + &edit("l");
    assert_eq!(run(&both, &["-o", "h"]), all_old(1));
    // A new output holds what there is, and an older one gives way to text.
    assert_eq!(run(&absent, &["-o", "made"]), all_old(1));
    assert_eq!(fs::read(root.join("made")).unwrap(), b"");
    let (status, _, _, kept) = run(&edit("h"), &["-o", "kept"]);
    assert_eq!((status, kept.as_str()), (Some(0), "new\n"));
    fs::remove_dir_all(root).unwrap();
}

/// The mode belongs to the direction that was applied, and to a file that took some of
/// the patch. The reference sets one in every run here except the skipped one.
#[test]
fn a_mode_needs_an_applied_hunk() {
    use std::os::unix::fs::PermissionsExt;
    let root = std::env::temp_dir().join(format!("patch-mode-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let run = |delta: &str, text: Option<&str>, args: &str| {
        let _ = fs::remove_file(root.join("f"));
        if let Some(text) = text {
            fs::write(root.join("f"), text).unwrap();
            fs::set_permissions(root.join("f"), fs::Permissions::from_mode(0o600)).unwrap();
        }
        fs::write(root.join("delta"), format!("diff --git a/f b/f\n{delta}")).unwrap();
        Command::new(env!("CARGO_BIN_EXE_patch"))
            .current_dir(&root)
            .args(["-p1", "-i", "delta"])
            .args(args.split_whitespace())
            .output()
            .unwrap();
        let mode = fs::metadata(root.join("f")).unwrap().permissions().mode();
        mode & 0o777
    };
    let edit =
        "old mode 100644\nnew mode 100755\n--- a/f\n+++ b/f\n@@ -1,2 +1,2 @@\n a\n-old\n+new\n";
    let made = "new file mode 100644\n--- /dev/null\n+++ b/f\n@@ -0,0 +1 @@\n+new\n";
    let gone = "deleted file mode 100755\n--- a/f\n+++ /dev/null\n@@ -1 +0,0 @@\n-old\n";
    for (delta, text, args, mode) in [
        // Nothing was applied.
        (edit, Some("other\n"), "-f", 0o600),
        (edit, Some("other\n"), "-R", 0o600),
        (edit, Some("a\nnew\n"), "-N", 0o600),
        (edit, Some("other\n"), "--merge", 0o600),
        (made, Some("other\n"), "-f", 0o600),
        (gone, Some("other\n"), "-f -R", 0o600),
        // Applied as asked, or found in place.
        (edit, Some("a\nold\n"), "", 0o755),
        (edit, Some("a\nnew\n"), "-R", 0o644),
        (edit, Some("a\nnew\n"), "--merge", 0o755),
        // Turned around.
        (edit, Some("a\nnew\n"), "-t", 0o644),
        (edit, Some("a\nold\n"), "-t -R", 0o755),
        (gone, None, "-t", 0o755),
    ] {
        assert_eq!(run(delta, text, args), mode, "{delta}{text:?} {args}");
    }
    fs::remove_dir_all(root).unwrap();
}
