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
        for f in ["f", "z"] {
            assert_eq!(fs::read_to_string(root.join(f)).unwrap(), "new\n");
        }
        assert_eq!(r.status.code(), Some(0));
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
    use std::os::unix::fs::{PermissionsExt, symlink};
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

/// Runs patch -p1 in a directory of its own.
struct Tree(std::path::PathBuf);
impl Tree {
    fn new(name: &str, files: &[(&str, &str)]) -> Self {
        let root = std::env::temp_dir().join(format!("patch-{name}-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        for (file, text) in files {
            fs::create_dir_all(root.join(file).parent().unwrap()).unwrap();
            fs::write(root.join(file), text).unwrap();
        }
        Self(root)
    }
    /// The exit status, and what patch wrote.
    fn patch(&self, delta: &str, args: &[&str]) -> (Option<i32>, String) {
        let input = self.0.with_extension("delta");
        fs::write(&input, delta).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_patch"))
            .current_dir(&self.0)
            .args(["-f", "-p1", "-i"])
            .arg(&input)
            .args(args)
            .output()
            .unwrap();
        fs::remove_file(input).unwrap();
        let text = [out.stdout, out.stderr].concat();
        (out.status.code(), String::from_utf8(text).unwrap())
    }
    /// The files at the top, each with its text.
    fn files(&self) -> Vec<(String, String)> {
        let mut files: Vec<_> = fs::read_dir(&self.0)
            .unwrap()
            .map(|e| e.unwrap())
            .filter(|e| e.file_type().unwrap().is_file())
            .map(|e| {
                let name = e.file_name().into_string().unwrap();
                (name, fs::read_to_string(e.path()).unwrap())
            })
            .collect();
        files.sort();
        files
    }
    fn check(&self, expected: &[(&str, &str)]) {
        let files = self.files();
        let files: Vec<_> = files.iter().map(|(a, b)| (&a[..], &b[..])).collect();
        assert_eq!(files, expected);
    }
}
impl Drop for Tree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn rename(old: &str, new: &str) -> String {
    let names = format!("rename from {old}\nrename to {new}\n");
    format!("diff --git a/{old} b/{new}\nsimilarity index 100%\n{names}")
}
fn change(file: &str, old: &str, new: &str) -> String {
    let heads = format!("diff --git a/{file} b/{file}\n--- a/{file}\n+++ b/{file}\n");
    format!("{heads}@@ -1 +1 @@\n-{old}\n+{new}\n")
}

/// On a file system that takes no account of case, the two names are one.
#[test]
fn a_name_that_changes_case() {
    let tree = Tree::new("case", &[("README", "old\n")]);
    let hunk = "--- a/README\n+++ b/Readme\n@@ -1 +1 @@\n-old\n+new\n";
    let (status, _) = tree.patch(&(rename("README", "Readme") + hunk), &[]);
    assert_eq!(status, Some(0));
    tree.check(&[("Readme", "new\n")]);
}
/// A file that a rename replaces is kept, unless the changes made with it have another
/// place for it.
#[test]
fn a_replaced_file_is_kept() {
    let files = [("a", "A\n"), ("b", "B\n"), ("d", "D\n")];
    let tree = Tree::new("commits", &files);
    let commits = [rename("a", "b"), rename("b", "c"), rename("d", "c")];
    let (status, _) = tree.patch(&commits.join("commit 2\n"), &[]);
    assert_eq!(status, Some(0));
    tree.check(&[("b.orig", "B\n"), ("c", "D\n"), ("c.orig", "A\n")]);

    // Within one patch, a chain needs no backup.
    let tree = Tree::new("chain", &files);
    tree.patch(&(rename("a", "b") + &rename("b", "c")), &[]);
    tree.check(&[("b", "A\n"), ("c", "B\n"), ("d", "D\n")]);

    // Here the rename that would have carried the old file away is refused.
    let tree = Tree::new("refused", &files);
    let (status, _) = tree.patch(&(rename("a", "b") + &rename("b", "../c")), &[]);
    assert_eq!(status, Some(1));
    tree.check(&[("b", "A\n"), ("b.orig", "B\n"), ("d", "D\n")]);

    // Two files get one name in turn, and both of the replaced files stay.
    let tree = Tree::new("turns", &files);
    tree.patch(
        &[rename("a", "b"), rename("d", "b")].join("commit 2\n"),
        &[],
    );
    tree.check(&[("b", "D\n"), ("b.orig", "B\n"), ("b.~1~", "A\n")]);
}
/// A rename that cannot be done leaves every file of the patch as it was.
#[test]
fn a_folder_that_takes_no_file() {
    use std::os::unix::fs::PermissionsExt;
    let files = [("new", "N\n"), ("old", "O\n"), ("ro/x", "")];
    let tree = Tree::new("locked", &files);
    let mode = |bits| fs::set_permissions(tree.0.join("ro"), fs::Permissions::from_mode(bits));
    mode(0o555).unwrap();
    // The administrator can write anywhere.
    let bars = fs::write(tree.0.join("ro/y"), "").is_err();
    let (status, text) = tree.patch(&(rename("new", "old") + &rename("old", "ro/old")), &[]);
    mode(0o755).unwrap();
    if bars {
        assert_eq!(status, Some(2));
        assert!(text.contains("ro/old"), "{text}");
        tree.check(&files[..2]);
    }
}
#[test]
fn a_change_and_a_rename_in_a_row() {
    let tree = Tree::new("row", &[("a", "1\n")]);
    let parts = [
        change("a", "1", "2"),
        rename("a", "b"),
        change("b", "2", "3"),
    ];
    assert_eq!(tree.patch(&parts.concat(), &[]).0, Some(0));
    tree.check(&[("b", "3\n")]);
}
#[test]
fn an_empty_file_that_is_renamed_with_remove_empty_files() {
    let tree = Tree::new("empty", &[("a", "")]);
    assert_eq!(tree.patch(&rename("a", "b"), &["-E"]).0, Some(0));
    tree.check(&[]);
    // The file that it would replace is kept.
    let tree = Tree::new("empty-over", &[("a", ""), ("b", "B\n")]);
    assert_eq!(tree.patch(&rename("a", "b"), &["-E"]).0, Some(0));
    tree.check(&[("b.orig", "B\n")]);
}
#[test]
fn a_link_in_the_place_of_a_rename() {
    for follow in [false, true] {
        let tree = Tree::new("link", &[("a", "A\n"), ("real", "R\n")]);
        std::os::unix::fs::symlink("real", tree.0.join("b")).unwrap();
        let args: &[&str] = if follow { &["--follow-symlinks"] } else { &[] };
        let (status, _) = tree.patch(&rename("a", "b"), args);
        assert_eq!(status, Some(i32::from(!follow)));
        if follow {
            tree.check(&[("b", "A\n"), ("b.orig", "R\n"), ("real", "R\n")]);
        } else {
            tree.check(&[("a", "A\n"), ("real", "R\n")]);
        }
    }
}
/// A binary change is reported, and makes no empty file. What follows its data can be
/// another commit.
#[test]
fn binary_changes_are_reported() {
    let summary = "index 0000000..1234567\nBinary files /dev/null and b/i differ\n";
    let data =
        "index 0000000..1234567\nGIT binary patch\nliteral 1\nIcmZPo\n\nliteral 0\nHcmV?d\n\n";
    for text in [summary, data] {
        let tree = Tree::new("binary", &[("a", "A\n"), ("b", "B\n")]);
        let binary = format!("diff --git a/i b/i\nnew file mode 100644\n{text}");
        let delta = rename("a", "b") + &binary + "-- \n2\n\nFrom 1\n" + &rename("b", "c");
        let (status, text) = tree.patch(&delta, &[]);
        assert_eq!(status, Some(1), "{text}");
        assert!(text.contains("File i: git binary diffs are not supported."));
        tree.check(&[("b.orig", "B\n"), ("c", "A\n")]);
    }
}
/// The script is from diff3 -e, whose last command takes the dots off again. The original
/// passes over it, and over every other command that diff does not write.
#[test]
fn an_ed_script_applies_whole_or_not_at_all() {
    let tree = Tree::new("dots", &[("f", "1\n2\n3\n")]);
    let run = |script: &str| tree.patch(script, &["f"]);
    assert_eq!(run("2c\n..x\n..y\n.\n2,3s/^\\.//\n").0, Some(0));
    tree.check(&[("f", "1\n.x\n.y\n3\n")]);
    for command in [
        "2s/x/z/",
        "$d",
        "2,3j",
        "1m2",
        "g/x/d",
        "/x/d",
        "9d",
        "3s/^\\.//",
        "s#2#red#",
        "s",
        "j",
        "m0",
        "t0",
        "r f",
        "e f",
        "u",
        "x",
        "g#2#d",
        "@@ -2 +2 @@",
    ] {
        let (status, text) = run(&format!("1d\n{command}\n"));
        assert_eq!(status, Some(2), "{command}");
        assert!(text.contains("malformed patch at line 2: "), "{text}");
        tree.check(&[("f", "1\n.x\n.y\n3\n")]);
    }
    // A heading that is cut says nothing.
    assert_eq!(run("diff --git ").0, Some(2));
    // These do not change the text, or are none.
    assert_eq!(run("Some words.\n1d\nw\nq\n10 lines\n").0, Some(0));
    tree.check(&[("f", ".x\n.y\n3\n")]);
}
/// The backup of the old b would get the name that c gets. It gets another one.
#[test]
fn a_backup_and_a_rename_with_one_name() {
    let files = [("a", "A\n"), ("b", "B\n"), ("c", "C\n")];
    let tree = Tree::new("backup-place", &files);
    let delta = rename("a", "b") + &rename("c", "b.orig");
    assert_eq!(tree.patch(&delta, &[]).0, Some(0));
    tree.check(&[("b", "A\n"), ("b.orig", "C\n"), ("b.~1~", "B\n")]);

    // The original writes the backup of x over x.orig, and loses its text.
    for delta in [
        change("x", "1", "2") + &change("x.orig", "7", "8"),
        change("x.orig", "7", "8") + &change("x", "1", "2"),
    ] {
        let tree = Tree::new("backup-edit", &[("x", "1\n"), ("x.orig", "7\n")]);
        assert_eq!(tree.patch(&delta, &["-b"]).0, Some(0));
        tree.check(&[
            ("x", "2\n"),
            ("x.orig", "8\n"),
            ("x.orig.orig", "7\n"),
            ("x.~1~", "1\n"),
        ]);
    }
}
fn plain(f: &str, old: &str, new: &str) -> String {
    format!("--- {f}\n+++ {f}\n@@ -1 +1 @@\n-{old}\n+{new}\n")
}
/// A name can have a dot in front, in the patch or in -B, and -B can lead through a link.
#[test]
fn a_backup_and_a_file_of_the_patch_in_two_spellings() {
    let tree = Tree::new("dots-in-names", &[("x", "1\n"), ("x.orig", "7\n")]);
    let delta = plain("./x", "1", "2") + &plain("./x.orig", "7", "8");
    assert_eq!(tree.patch(&delta, &["-p0", "-b"]).0, Some(0));
    let changed = [("x", "2\n"), ("x.orig", "8\n")];
    let kept = [("x.orig.orig", "7\n"), ("x.~1~", "1\n")];
    tree.check(&[changed, kept].concat());

    for prefix in ["./bak/", "link/"] {
        let tree = Tree::new("prefix", &[("x", "1\n"), ("bak/x", "7\n")]);
        std::os::unix::fs::symlink("bak", tree.0.join("link")).unwrap();
        let delta = plain("x", "1", "2") + &plain("bak/x", "7", "8");
        assert_eq!(tree.patch(&delta, &["-p0", "-b", "-B", prefix]).0, Some(0));
        tree.check(&[("x", "2\n"), ("x.~1~", "1\n")]);
        assert_eq!(fs::read(tree.0.join("bak/x")).unwrap(), b"8\n");
    }
    // The rejects of x do not replace x.rej either, and never x itself.
    let tree = Tree::new("rejects", &[("x", "1\n"), ("x.rej", "7\n")]);
    let refused = plain("x", "9", "2");
    let delta = refused.clone() + &plain("x.rej", "7", "8");
    assert_eq!(tree.patch(&delta, &["-p0"]).0, Some(1));
    tree.check(&[
        ("x", "1\n"),
        ("x.orig", "1\n"),
        ("x.rej", "8\n"),
        ("x.rej.rej", &refused),
    ]);
    let (status, _) = tree.patch(&refused, &["-p0", "-r", "./x"]);
    assert_eq!(status, Some(2));
    assert_eq!(fs::read(tree.0.join("x")).unwrap(), b"1\n");
}
/// One accent can be a character of its own, or part of one. Many file systems hold the two
/// names as one. The second file is there before, or the patch makes it.
#[test]
fn a_backup_and_a_file_of_the_patch_with_an_accent() {
    let (one, two) = ("caf\u{e9}", "cafe\u{301}.orig");
    let texts = |tree: &Tree| {
        let mut texts: Vec<_> = tree.files().into_iter().map(|(_, text)| text).collect();
        texts.sort();
        texts
    };
    for (first, second) in [(one, two), ("x", "X.orig"), ("x", "x.orig")] {
        let tree = Tree::new("accent", &[(first, "1\n"), (second, "7\n")]);
        let delta = plain(first, "1", "2") + &plain(second, "7", "8");
        assert_eq!(tree.patch(&delta, &["-p0", "-b"]).0, Some(0));
        assert_eq!(texts(&tree), ["1\n", "2\n", "7\n", "8\n"]);

        let tree = Tree::new("accent-made", &[(first, "1\n")]);
        let made = format!("--- /dev/null\n+++ {second}\n@@ -0,0 +1 @@\n+8\n");
        let delta = plain(first, "1", "2") + &made;
        assert_eq!(tree.patch(&delta, &["-p0", "-b"]).0, Some(0));
        // The backup of the file that was not there is empty.
        assert_eq!(texts(&tree), ["", "1\n", "2\n", "8\n"]);
        assert_eq!(fs::read(tree.0.join(second)).unwrap(), b"8\n");
    }
}
/// The name of the backup in a header does not keep the backup from it.
#[test]
fn a_header_that_names_the_backup() {
    let tree = Tree::new("header", &[("x", "1\n")]);
    let edit = |old, new| plain("x", old, new).replace("--- x", "--- x.orig");
    let delta = edit("1", "2") + &edit("2", "3");
    assert_eq!(tree.patch(&delta, &["-p0", "-b"]).0, Some(0));
    tree.check(&[("x", "3\n"), ("x.orig", "1\n")]);
}
/// With the suffix .rej, a backup and a reject file want one name.
#[test]
fn rejects_and_backups_with_one_name() {
    let refused = plain("x", "9", "2");
    let files = [("x", "1\n"), ("x.rej", "7\n")];
    let tree = Tree::new("one-suffix", &files);
    let delta = refused.clone() + &plain("x.rej", "7", "8");
    let args = ["-p0", "-b", "-z", ".rej"];
    assert_eq!(tree.patch(&delta, &args).0, Some(1));
    tree.check(&[
        ("x", "1\n"),
        ("x.rej", "8\n"),
        ("x.rej.rej", &refused),
        ("x.rej.~1~", "7\n"),
        ("x.~1~", "1\n"),
    ]);
    // The patch makes x.rej after the rejects have got the name.
    let tree = Tree::new("late", &files[..1]);
    let made = "--- /dev/null\n+++ x.rej\n@@ -0,0 +1 @@\n+8\n";
    let delta = [&refused, made, &refused].concat();
    let (status, text) = tree.patch(&delta, &["-p0", "--no-backup-if-mismatch"]);
    assert_eq!(status, Some(1));
    assert!(text.contains("are in x.rej.rej"), "{text}");
    let twice = refused.repeat(2);
    tree.check(&[("x", "1\n"), ("x.rej", "8\n"), ("x.rej.rej", &twice)]);
}
/// No rejects are written through a link, or over a file of the patch. The original opens no
/// link for them either, with the same message.
#[test]
fn a_reject_file_that_is_another_file() {
    let refused = plain("x", "9", "2");
    let both = refused.clone() + &plain("y", "7", "8");
    let files = [("x", "1\n"), ("y", "7\n")];
    for link in ["x", "y", "none"] {
        let tree = Tree::new("reject-link", &files);
        std::os::unix::fs::symlink(link, tree.0.join("rejects")).unwrap();
        let args = ["-p0", "--no-backup-if-mismatch", "-r", "rejects"];
        let (status, text) = tree.patch(&refused, &args);
        assert_eq!(status, Some(2));
        let why = "Can't create file rejects : Too many levels of symbolic links";
        assert!(text.contains(why), "{text}");
        tree.check(&files);
    }
    let tree = Tree::new("reject-over", &files);
    fs::hard_link(tree.0.join("y"), tree.0.join("z")).unwrap();
    for name in ["y", "z"] {
        let (status, text) = tree.patch(&both, &["-p0", "-r", name]);
        assert_eq!(status, Some(2));
        assert!(text.contains("Can't save rejects to"), "{text}");
        tree.check(&[files[0], files[1], ("z", "7\n")]);
    }
    // A device takes the rejects and the result.
    let null = ["-p0", "-o", "/dev/null", "-r", "/dev/null"];
    assert_eq!(tree.patch(&refused, &null).0, Some(1));
}
/// The folder of the first part is in the way of its file, which shows only when the other
/// files are in their places.
#[test]
fn a_failure_after_files_have_changed_takes_all_back() {
    let files = [
        ("m", "M\n"),
        ("n", "user text\n"),
        ("n.orig", "older\n"),
        ("z", "Z\n"),
    ];
    let tree = Tree::new("undone", &files);
    let link = tree.0.join("n");
    fs::hard_link(&link, tree.0.with_extension("link")).unwrap();
    let make = |f: &str| {
        let heads = format!("diff --git a/{f} b/{f}\nnew file mode 100644\n--- /dev/null\n");
        format!("{heads}+++ b/{f}\n@@ -0,0 +1 @@\n+new\n")
    };
    let mode = "diff --git a/z b/z\nold mode 100644\nnew mode 100755\n";
    let delta = make("x") + &make("x/y") + mode + &rename("m", "n");
    for args in [&[][..], &["-b"]] {
        let (status, text) = tree.patch(&delta, args);
        assert_eq!(status, Some(2), "{text}");
        tree.check(&files);
        assert_eq!(fs::read_dir(&tree.0).unwrap().count(), files.len());
    }
    // It is the same file, too.
    use std::os::unix::fs::MetadataExt;
    assert_eq!(fs::metadata(link).unwrap().nlink(), 2);
    fs::remove_file(tree.0.with_extension("link")).unwrap();
}
/// README.~1~ holds the first text, also when the next patch says Readme.
#[test]
fn numbered_backups_of_a_name_in_two_spellings() {
    let tree = Tree::new("numbers", &[("README", "1\n")]);
    if !one_name(&tree, "x", "X") {
        return;
    }
    let args = ["-V", "numbered", "-b"];
    assert_eq!(tree.patch(&change("README", "1", "2"), &args).0, Some(0));
    assert_eq!(tree.patch(&change("Readme", "2", "3"), &args).0, Some(0));
    let mut kept: Vec<_> = tree.files().into_iter().map(|(_, text)| text).collect();
    kept.sort();
    assert_eq!(kept, ["1\n", "2\n", "3\n"]);
}
/// Whether the file system holds two names that differ in this way as one.
fn one_name(tree: &Tree, a: &str, b: &str) -> bool {
    fs::write(tree.0.join(a), "").unwrap();
    let one = tree.0.join(b).exists();
    fs::remove_file(tree.0.join(a)).unwrap();
    one
}
/// Two results for one place would lose one of them, so nothing is changed.
#[test]
fn two_names_that_are_one() {
    let files = [("a", "A\n"), ("b", "B\n")];
    for (one, two) in [("README", "Readme"), ("\u{c9}", "\u{e9}")] {
        let tree = Tree::new("one-place", &files);
        let delta = change("a", "A", "2") + &rename("a", one) + &rename("b", two);
        let same = one_name(&tree, one, two);
        let (status, text) = tree.patch(&delta, &[]);
        if same {
            assert_eq!(status, Some(2), "{text}");
            assert!(text.contains("have one place"), "{text}");
            tree.check(&[("a", "2\n"), files[1]]);
        } else {
            assert_eq!(status, Some(0), "{text}");
            tree.check(&[(one, "2\n"), (two, "B\n")]);
        }
        assert_eq!(fs::read_dir(&tree.0).unwrap().count(), 2);
    }
}
/// The second name is too long, so the file that the first one replaces stays.
#[test]
fn a_name_that_the_folder_cannot_hold() {
    let files = [("new", "N\n"), ("notes", "O\n")];
    let tree = Tree::new("long", &files);
    let delta = rename("new", "Notes") + &rename("notes", &"n".repeat(300));
    assert_eq!(tree.patch(&delta, &[]).0, Some(2));
    tree.check(&files);
    assert_eq!(fs::read_dir(&tree.0).unwrap().count(), 2);
}
/// A file with another hard link can be known by two spellings of its name too.
#[test]
fn a_linked_file_whose_name_changes_case() {
    for (old, new) in [("README", "Readme"), ("\u{c9}", "\u{e9}")] {
        let tree = Tree::new("linked", &[(old, "old\n")]);
        fs::hard_link(tree.0.join(old), tree.0.join("other")).unwrap();
        let same = one_name(&tree, "x", "X");
        assert_eq!(tree.patch(&rename(old, new), &["-b"]).0, Some(0));
        let (kept, extra) = (format!("{old}.orig"), format!("{new}.orig"));
        let mut expected = vec![(new, "old\n"), ("other", "old\n"), (&kept, "old\n")];
        if !same {
            // The backup of a name that no file had.
            expected.push((&extra, ""));
        }
        expected.sort();
        tree.check(&expected);
        // The other name of the file is not a spelling of this one.
        let tree = Tree::new("two-links", &[("a", "A\n")]);
        fs::hard_link(tree.0.join("a"), tree.0.join("b")).unwrap();
        assert_eq!(tree.patch(&rename("a", "b"), &["-b"]).0, Some(0));
        tree.check(&[("a.orig", "A\n"), ("b", "A\n"), ("b.orig", "A\n")]);
    }
}
/// A patch that came with carriage returns ends its binary data at a line that has one.
#[test]
fn binary_data_with_carriage_returns() {
    let tree = Tree::new("binary-returns", &[("a", "A\n"), ("b", "B\n")]);
    let data = "GIT binary patch\nliteral 1\nIcmZPo\n\nliteral 0\nHcmV?d\n\n";
    let binary = format!("diff --git a/i b/i\nnew file mode 100644\n{data}");
    let delta = rename("a", "b") + &binary + "-- \n2\n\nFrom 1\n" + &rename("b", "c");
    assert_eq!(tree.patch(&delta.replace('\n', "\r\n"), &[]).0, Some(1));
    tree.check(&[("b.orig", "B\n"), ("c", "A\n")]);
}
/// A folder that cannot be listed still takes a backup, and a file that cannot be read stops
/// the run with its name.
#[test]
fn what_cannot_be_listed_or_read() {
    use std::os::unix::fs::PermissionsExt;
    let tree = Tree::new("unlisted", &[]);
    let (dir, file) = (tree.0.join("d"), tree.0.join("d/f"));
    fs::create_dir(&dir).unwrap();
    fs::write(&file, "1\n").unwrap();
    let mode = |path: &std::path::Path, bits| {
        fs::set_permissions(path, fs::Permissions::from_mode(bits)).unwrap()
    };
    let steps = [
        ("1", "2", "numbered"),
        ("2", "3", "t"),
        ("3", "4", "existing"),
    ];
    for (old, new, method) in steps {
        mode(&dir, 0o300);
        assert_eq!(
            tree.patch(&change("d/f", old, new), &["-b", "-V", method])
                .0,
            Some(0)
        );
        mode(&dir, 0o700);
    }
    for (name, text) in [
        ("f", "4\n"),
        ("f.~1~", "1\n"),
        ("f.~2~", "2\n"),
        ("f.~3~", "3\n"),
    ] {
        // The numbered backups can be seen by root, whom no mode stops.
        let name = if name == "f.~3~" && !dir.join(name).exists() {
            "f.orig"
        } else {
            name
        };
        assert_eq!(fs::read_to_string(dir.join(name)).unwrap(), text, "{name}");
    }
    mode(&file, 0);
    if fs::read(&file).is_err() {
        let (status, text) = tree.patch(&change("d/f", "4", "5"), &[]);
        assert_eq!(status, Some(2));
        assert!(
            text.contains("Can't open file d/f : Permission denied"),
            "{text}"
        );
        let (status, text) = tree.patch(&change("d/f", "4", "5"), &["--read-only=fail"]);
        assert_eq!(status, Some(1));
        assert!(
            text.contains("File d/f is read-only; refusing to patch"),
            "{text}"
        );
    }
    mode(&file, 0o600);
    assert_eq!(fs::read_to_string(&file).unwrap(), "4\n");
}
/// A numbered backup of another spelling can hold the name, which a listing does not show.
#[test]
fn a_numbered_backup_of_another_spelling() {
    let tree = Tree::new("spelling", &[("X.~1~", "first\n"), ("x", "1\n")]);
    let delta = change("x", "1", "2");
    assert_eq!(tree.patch(&delta, &["-b", "-V", "numbered"]).0, Some(0));
    assert_eq!(fs::read_to_string(tree.0.join("X.~1~")).unwrap(), "first\n");
}
/// A symbolic link that a Git patch replaces is kept, and no name leads through a new one.
#[test]
fn links_of_a_git_patch() {
    let tree = Tree::new("links", &[("f", "1\n")]);
    for (to, name) in [("old", "l"), ("lost", "m")] {
        std::os::unix::fs::symlink(to, tree.0.join(name)).unwrap();
    }
    fs::create_dir(tree.0.join("out")).unwrap();
    let mode = "index 1..2 120000\n";
    let delta = rename("l", "m")
        + mode
        + "diff --git a/n b/n\nnew file mode 120000\n--- /dev/null\n+++ b/n\n@@ -0,0 +1 @@\n+out\n\\ No newline at end of file\n"
        + &rename("f", "n/f");
    let (status, text) = tree.patch(&delta, &[]);
    assert_eq!(status, Some(1), "{text}");
    let link = |name| fs::read_link(tree.0.join(name)).unwrap();
    assert_eq!(
        [link("m"), link("m.orig"), link("n")].map(|l| l.display().to_string()),
        ["old", "lost", "out"]
    );
    assert_eq!(fs::read_dir(tree.0.join("out")).unwrap().count(), 0);
    assert_eq!(fs::read_to_string(tree.0.join("f")).unwrap(), "1\n");
}

/// A Git patch that makes a symbolic link.
fn link(name: &str, to: &str) -> String {
    let head = format!("diff --git a/{name} b/{name}\nnew file mode 120000\n--- /dev/null\n");
    format!("{head}+++ b/{name}\n@@ -0,0 +1 @@\n+{to}\n\\ No newline at end of file\n")
}
#[test]
fn a_backup_does_not_go_through_a_link() {
    let tree = Tree::new("backup-link", &[("w/a", "1\n"), ("out/f", "precious\n")]);
    let work = tree.0.join("w").canonicalize().unwrap();
    let whole = format!("{}/.pc/", work.display());
    let new = "diff --git a/x/f b/x/f\nnew file mode 100644\n--- /dev/null\n+++ b/x/f\n";
    let delta = link(".pc/x", "../../out") + new + "@@ -0,0 +1 @@\n+other\n";
    let later = rename("a", "b") + &delta;
    // GNU patch follows the link when the prefix is a whole path.
    for prefix in [["-B", ".pc/"], ["-B", &whole]] {
        for delta in [&delta, &later] {
            let args = [&["-d", "w", "-b"], &prefix[..]].concat();
            let (status, text) = tree.patch(delta, &args);
            assert_eq!(status, Some(2), "{text}");
            assert_eq!(
                fs::read_to_string(tree.0.join("out/f")).unwrap(),
                "precious\n"
            );
            assert!(!work.join("x").exists() && work.join("a").exists());
            let _ = fs::remove_dir_all(work.join(".pc"));
        }
    }
    // The prefix of -Y can have a folder too.
    let delta = link("d", "../out") + &change("a", "1", "2");
    let (status, text) = tree.patch(&delta, &["-d", "w", "-b", "-Y", "d/"]);
    assert_eq!(status, Some(2), "{text}");
    assert_eq!(fs::read_dir(tree.0.join("out")).unwrap().count(), 1);
    // The caller's -B leads through a link, but not to where the patch moves it.
    std::os::unix::fs::symlink(".", work.join("l")).unwrap();
    let moves = "diff --git a/l b/l\nindex 1..2 120000\n--- a/l\n+++ b/l\n@@ -1 +1 @@\n-.\n";
    let end = "\\ No newline at end of file\n";
    let delta = format!("{moves}{end}+../out\n{end}") + &change("a", "1", "2");
    let (status, text) = tree.patch(&delta, &["-d", "w", "-b", "-B", "l/kept."]);
    assert_eq!(status, Some(2), "{text}");
    assert_eq!(fs::read_dir(tree.0.join("out")).unwrap().count(), 1);
    // A link outside of the working folder is the caller's.
    std::os::unix::fs::symlink("out", tree.0.join("kept")).unwrap();
    let (status, text) = tree.patch(&change("a", "1", "2"), &["-d", "w", "-b", "-B", "../kept/"]);
    assert_eq!(status, Some(0), "{text}");
    assert_eq!(fs::read_to_string(tree.0.join("out/a")).unwrap(), "1\n");
}

/// The part of a Git patch that makes a file, or deletes one.
fn whole(name: &str, text: &str, makes: bool) -> String {
    let (word, heads, hunk) = if makes {
        (
            "new",
            format!("--- /dev/null\n+++ b/{name}\n"),
            "-0,0 +1 @@\n+",
        )
    } else {
        (
            "deleted",
            format!("--- a/{name}\n+++ /dev/null\n"),
            "-1 +0,0 @@\n-",
        )
    };
    format!("diff --git a/{name} b/{name}\n{word} file mode 100644\n{heads}@@ {hunk}{text}\n")
}
/// A name that one part of a Git patch frees can be used by the next parts, also for a
/// directory. The renames around them still mean the files from before the patch.
#[test]
fn a_name_that_goes_is_free_for_the_parts_that_follow() {
    let unlink = link("d", "other")
        .replace("new file", "deleted file")
        .replace(
            "--- /dev/null\n+++ b/d\n@@ -0,0 +1 @@\n+",
            "--- a/d\n+++ /dev/null\n@@ -1 +0,0 @@\n-",
        );
    let around = |parts: &str| rename("a", "b") + parts + &rename("b", "c");
    let below = [("b", "A\n"), ("c", "B\n"), ("d/f", "new\n")];
    let instead = [("b", "A\n"), ("c", "B\n"), ("d", "new\n")];
    // What d is before: a link, a file, or a directory with one file.
    for (before, parts, after) in [
        (
            None,
            unlink.clone() + &whole("d/f", "new", true),
            &below[..],
        ),
        (None, unlink.clone() + &whole("d", "new", true), &instead),
        (
            Some("d"),
            whole("d", "D", false) + &whole("d/f", "new", true),
            &below,
        ),
        (
            Some("d"),
            rename("d", "e") + &whole("d/f", "new", true),
            &below,
        ),
        (
            Some("d/f"),
            whole("d/f", "D", false) + &whole("d", "new", true),
            &instead,
        ),
        (
            Some("d/x/f"),
            rename("d/x/f", "e") + &whole("d", "new", true),
            &instead,
        ),
    ] {
        let tree = || {
            let mut files = vec![("a", "A\n"), ("b", "B\n"), ("other/f", "precious\n")];
            files.extend(before.map(|name| (name, "D\n")));
            let tree = Tree::new("free", &files);
            if before.is_none() {
                std::os::unix::fs::symlink("other", tree.0.join("d")).unwrap();
            }
            tree
        };
        for args in [&["--no-backup-if-mismatch"][..], &[], &["-b"]] {
            // With -b, the backup of d/f keeps the directory.
            if args == ["-b"] && before.is_some_and(|name| name != "d") {
                continue;
            }
            let tree = tree();
            let text = |name: &str| fs::read_to_string(tree.0.join(name)).unwrap();
            let delta = around(&parts);
            let (status, said) = tree.patch(&delta, &[args, &["--dry-run"]].concat());
            assert_eq!((status, text("b")), (Some(0), "B\n".into()), "{said}");
            let (status, said) = tree.patch(&delta, args);
            assert_eq!(status, Some(0), "{said}");
            for (name, expected) in after {
                assert_eq!(text(name), *expected, "{name} {args:?} {delta}");
            }
            assert_eq!(text("other/f"), "precious\n");
        }
        // A failure takes all of it back.
        let tree = tree();
        fs::write(tree.0.join("m"), "M\n").unwrap();
        let long = rename("m", &"x".repeat(300));
        let (status, said) = tree.patch(&(around(&parts) + &long), &[]);
        assert_eq!(status, Some(2), "{said}");
        let link = fs::read_link(tree.0.join("d")).ok();
        assert_eq!(link.is_some(), before.is_none(), "{parts}");
        for (name, text) in [("a", "A\n"), ("b", "B\n"), ("m", "M\n")] {
            assert_eq!(fs::read_to_string(tree.0.join(name)).unwrap(), text);
        }
        if let Some(name) = before {
            assert_eq!(fs::read_to_string(tree.0.join(name)).unwrap(), "D\n");
        }
        let count = 4 + usize::from(before.is_some() || link.is_some());
        assert_eq!(fs::read_dir(&tree.0).unwrap().count(), count);
        assert_eq!(fs::read_dir(tree.0.join("other")).unwrap().count(), 1);
    }

    // The rejects go to the new directory, and not through the link that was there.
    let tree = Tree::new("free-reject", &[("a", "A\n"), ("other/f", "precious\n")]);
    std::os::unix::fs::symlink("other", tree.0.join("d")).unwrap();
    let hunk = "--- a/a\n+++ b/d/f\n@@ -1 +1 @@\n-wrong\n+new\n";
    let (status, said) = tree.patch(&(unlink + &rename("a", "d/f") + hunk), &[]);
    assert_eq!(status, Some(1), "{said}");
    assert!(said.contains("saving rejects to file d/f.rej\n"), "{said}");
    let text = |name: &str| fs::read_to_string(tree.0.join(name)).unwrap();
    assert_eq!(text("d/f"), "A\n");
    assert!(text("d/f.rej").ends_with("-wrong\n+new\n"));
    assert_eq!(fs::read_dir(tree.0.join("other")).unwrap().count(), 1);
}

/// A name below a link that goes is not a name of the file that the link leads to: neither when
/// the new file is looked at, nor for a change of the other one, nor as the source of a copy.
#[test]
fn a_new_file_below_a_link_that_goes_is_a_file_of_its_own() {
    let (old, new) = ("--- /dev/null\n+++ b/d", "--- a/d\n+++ /dev/null");
    let gone = link("d", "src").replace("new file", "deleted file");
    let gone = gone
        .replace(old, new)
        .replace("-0,0 +1 @@\n+", "-1 +0,0 @@\n-");
    let check = |delta: &str, expected: &[(&str, &str)]| {
        let files = [
            ("a", "A\n"),
            ("b", "B\n"),
            ("src/f", "F\n"),
            ("src/g", "G\n"),
        ];
        let tree = Tree::new("strays", &files);
        std::os::unix::fs::symlink("src", tree.0.join("d")).unwrap();
        let (status, said) = tree.patch(delta, &["--no-backup-if-mismatch"]);
        assert_eq!(status, Some(0), "{said}");
        for (name, text) in expected {
            assert_eq!(fs::read_to_string(tree.0.join(name)).unwrap(), *text);
        }
    };
    let makes = |name| whole(name, "new", true);
    check(
        &(rename("a", "src/g") + &gone + &makes("d/g") + &rename("src/g", "c")),
        &[("c", "G\n"), ("src/g", "A\n"), ("d/g", "new\n")],
    );
    // The change of src/g comes after d/g was made, between the two renames.
    let parts = [
        change("src/f", "F", "f"),
        gone.clone(),
        makes("d/f") + &makes("d/g"),
        rename("a", "b"),
        change("src/g", "G", "g"),
        rename("b", "c"),
    ];
    check(
        &parts.concat(),
        &[
            ("b", "A\n"),
            ("c", "B\n"),
            ("d/f", "new\n"),
            ("d/g", "new\n"),
            ("src/g", "g\n"),
        ],
    );
    let copy = rename("d/g", "h").replace("rename", "copy");
    check(
        &(gone + &makes("d/g") + &copy),
        &[("h", "new\n"), ("src/g", "G\n")],
    );
}
/// GNU patch passes over the names, and says nothing.
#[test]
fn a_patch_that_ends_in_the_names_of_a_file_is_not_whole() {
    let names = "--- a/g\n+++ b/g\n";
    let start = "--- a/f\n+++ b/f\n@@ -1 +1 @@\n-one\n+two\n";
    for (end, whole) in [
        (names.to_string(), false),
        (format!("diff --git a/g b/g\n{names}\n"), false),
        (format!("{names}\nProperty changes on: g\n"), true),
    ] {
        let tree = Tree::new("names-end", &[("f", "one\n"), ("g", "one\n")]);
        let (status, said) = tree.patch(&format!("{start}{end}"), &[]);
        assert_eq!(status, Some(if whole { 0 } else { 2 }), "{said}");
        assert_eq!(said.contains("unexpected end of file in patch"), !whole, "{said}");
        tree.check(&[("f", "two\n"), ("g", "one\n")]);
    }
}

/// The backup of d/f keeps the directory d, so a file d cannot be made.
#[test]
fn a_dry_run_counts_the_backups() {
    let tree = Tree::new("dry-backup", &[("d/f", "one\n")]);
    let delta = whole("d/f", "one", false) + &whole("d", "two", true);
    for args in [&["-b", "--dry-run"][..], &["-b"]] {
        let (status, said) = tree.patch(&delta, args);
        assert_eq!(status, Some(1), "{said}");
        assert!(said.contains("File d is not a regular file"), "{said}");
    }
}

/// GNU patch refuses the file other, whose directory it keeps until the end.
#[test]
fn a_file_in_the_place_of_an_emptied_directory() {
    use std::os::unix::fs::PermissionsExt;
    let tree = Tree::new("emptied", &[("private/a", "a\n"), ("up/other/b", "b\n")]);
    let mode = |name| fs::metadata(tree.0.join(name)).unwrap().permissions().mode() & 0o777;
    for name in ["private", "up"] {
        fs::set_permissions(tree.0.join(name), fs::Permissions::from_mode(0o710)).unwrap();
    }
    let part = |name: &str, text: &str, makes: bool| {
        let all = whole(name, text, makes);
        all[all.find("--- ").unwrap()..].to_string()
    };
    let gone = part("private/a", "a", false) + &part("up/other/b", "b", false);
    let delta = gone + &part("up/other", "file", true) + &part("private/c", "c", true);
    let (status, said) = tree.patch(&delta, &["--verbose"]);
    assert_eq!(status, Some(0), "{said}");
    assert_eq!([mode("private"), mode("up")], [0o710; 2]);
    assert!(said.contains("Removed empty directory up/other\n"), "{said}");
    assert!(!said.contains("directory private") && !said.contains("directory up\n"), "{said}");
    assert_eq!(fs::read_to_string(tree.0.join("up/other")).unwrap(), "file\n");
    assert_eq!(fs::read_to_string(tree.0.join("private/c")).unwrap(), "c\n");
}

/// The names of the files that are gone can lead through a link that the patch has made.
#[test]
fn empty_directories_outside_stay() {
    let tree = Tree::new("outside", &[("w/a/b/c/f", "f\n"), ("w/old", "old\n")]);
    fs::create_dir_all(tree.0.join("victim/c")).unwrap();
    let whole_path = tree.0.join("victim");
    for to in ["../../victim", whole_path.to_str().unwrap()] {
        let delta = whole("a/b/c/f", "f", false) + &link("a/b", to) + &rename("old", "new");
        let (status, said) = tree.patch(&delta, &["-d", "w", "--verbose"]);
        assert_eq!(status, Some(0), "{said}");
        assert!(tree.0.join("w/a/b").is_symlink() && tree.0.join("w/new").exists());
        assert!(tree.0.join("victim/c").exists(), "{said}");
        fs::remove_dir_all(tree.0.join("w/a")).unwrap();
        fs::create_dir_all(tree.0.join("w/a/b/c")).unwrap();
        fs::write(tree.0.join("w/a/b/c/f"), "f\n").unwrap();
        fs::rename(tree.0.join("w/new"), tree.0.join("w/old")).unwrap();
    }
}

/// GNU patch refuses these, or leaves the empty line out.
#[test]
fn a_normal_diff_without_blanks_on_empty_lines() {
    for (change, after) in [
        ("1a2\n>\n", "one\n\ntwo\n\nthree\n"),
        ("3d2\n<\n", "one\ntwo\nthree\n"),
        ("3c3\n<\n---\n> x\n", "one\ntwo\nx\nthree\n"),
        ("1a2\n> x\n3d3\n<\n", "one\nx\ntwo\nthree\n"),
        ("  1a2,3\n  >\n  > x\n", "one\n\nx\ntwo\n\nthree\n"),
    ] {
        let name = format!("patch-no-blank-{}", std::process::id());
        let root = std::env::temp_dir().join(name);
        fs::create_dir(&root).unwrap();
        fs::write(root.join("f"), "one\ntwo\n\nthree\n").unwrap();
        fs::write(root.join("change"), change).unwrap();
        let run = Command::new(env!("CARGO_BIN_EXE_patch"))
            .current_dir(&root)
            .args(["-i", "change", "f"])
            .output()
            .unwrap();
        let text = fs::read_to_string(root.join("f")).unwrap();
        fs::remove_dir_all(root).unwrap();
        assert_eq!((text.as_str(), run.status.code()), (after, Some(0)), "{change}");
    }
}
/// With nothing to write, the run does not wait for a reader of the output.
#[test]
fn a_refused_file_waits_for_no_reader() {
    let tree = Tree::new("no-reader", &[("text", "old\n")]);
    std::os::unix::fs::symlink("text", tree.0.join("link")).unwrap();
    let made = std::process::Command::new("mkfifo").arg(tree.0.join("out")).status();
    assert!(made.unwrap().success());
    let hunk = "--- link\n+++ link\n@@ -1 +1 @@\n-old\n+new\n";
    for text in ["", hunk] {
        assert_eq!(tree.patch(text, &["-r", "-", "-o", "out", "link"]).0, Some(1));
    }
    // An empty result is one that nobody gets, which is an error.
    std::fs::write(tree.0.join("empty"), "").unwrap();
    assert_eq!(tree.patch("", &["-o", "out", "empty"]).0, Some(2));
    let hunk = "--- text\n+++ text\n@@ -1 +0,0 @@\n-old\n";
    assert_eq!(tree.patch(hunk, &["-o", "out", "text"]).0, Some(2));
}

/// Damaged names must not make a change disappear without a word.
#[test]
fn hunks_without_the_usual_names_count() {
    let hunk = "@@ -1 +1 @@\n-one\n+new\n";
    for (change, after, status) in [
        (format!("diff --git a/f b/f\nindex 1..2 100644\n{hunk}"), "new\n", 0),
        (format!("--- f\n{hunk}"), "new\n", 0),
        (format!("+++ f\n{hunk}"), "new\n", 0),
        (format!("diff --git a/f b/f\n--- a/f\n+++ b/f\n{hunk}@@ -x\n"), "one\n", 2),
        (format!("--- f\0\n+++ f\n{hunk}"), "one\n", 2),
    ] {
        let name = format!("patch-names-{}", std::process::id());
        let root = std::env::temp_dir().join(name);
        fs::create_dir(&root).unwrap();
        fs::write(root.join("f"), "one\n").unwrap();
        fs::write(root.join("change"), &change).unwrap();
        let run = Command::new(env!("CARGO_BIN_EXE_patch"))
            .current_dir(&root)
            .args(["-fp0", "-i", "change"])
            .args(change.starts_with("diff").then_some("-p1"))
            .output()
            .unwrap();
        let text = fs::read_to_string(root.join("f")).unwrap();
        fs::remove_dir_all(root).unwrap();
        assert_eq!((text.as_str(), run.status.code()), (after, Some(status)), "{change:?}");
    }
}

/// Text of a normal diff that an ed script would pass over.
#[test]
fn an_ed_script_ends_at_no_normal_diff() {
    for (change, after, status) in [
        ("3d\n1d\n", "two\n", 0),
        ("3d\n< 3\n2c2\n< two\n---\n> new\n", "one\ntwo\nthree\n", 2),
        ("3d\n2c2\n< two\n---\n> new\n", "one\ntwo\nthree\n", 2),
        ("1a\n< x\n.\n", "one\n< x\ntwo\nthree\n", 0),
    ] {
        let root = std::env::temp_dir().join(format!("patch-ed-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        fs::write(root.join("f"), "one\ntwo\nthree\n").unwrap();
        fs::write(root.join("change"), change).unwrap();
        let run = Command::new(env!("CARGO_BIN_EXE_patch"))
            .current_dir(&root)
            .args(["f", "change"])
            .output()
            .unwrap();
        let text = fs::read_to_string(root.join("f")).unwrap();
        fs::remove_dir_all(root).unwrap();
        assert_eq!((text.as_str(), run.status.code()), (after, Some(status)), "{change}");
    }
}
