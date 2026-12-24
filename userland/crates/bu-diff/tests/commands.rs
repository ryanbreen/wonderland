use bu_diff::*;

#[test]
fn loose_partial_keeps_original_context() {
    let result = apply_partial(
        b"a  b\nold\nwrong\n",
        b"@@ -1,2 +1,2 @@\n a b\n-old\n+new\n@@ -3 +3 @@\n-other\n+last\n",
        PatchOptions::default(),
        true,
    )
    .unwrap();
    assert_eq!(result.applied.bytes, b"a  b\nnew\nwrong\n");
    assert_eq!(result.rejected, vec![2]);
}

#[test]
fn consecutive_hunks_can_share_unchanged_context() {
    let delta = b"@@ -1,4 +1,4 @@\n-A\n+a\n x\n x\n x\n@@ -6,5 +6,5 @@\n x\n x\n x\n-B\n+b\n e\n";
    let r = apply(b"A\nx\nx\nx\nB\ne\n", delta, PatchOptions::default()).unwrap();
    assert_eq!(r.bytes, b"a\nx\nx\nx\nb\ne\n");
    assert_eq!(r.hunks[1].offset, -4);
}

/// diff --suppress-blank-empty writes a mark alone for an empty line.
#[test]
fn marks_without_a_blank() {
    for delta in [
        "2c2,3\n<\n---\n> x\n>\n",
        "***************\n*** 1,3 ****\n  a\n!\n  b\n--- 1,4 ----\n  a\n! x\n!\n  b\n",
        "@@ -1,3 +1,4 @@\n a\n-\n+x\n+\n b\n",
    ] {
        let r = apply(b"a\n\nb\n", delta.as_bytes(), PatchOptions::default()).unwrap();
        assert_eq!(r.bytes, b"a\nx\n\nb\n", "{delta}");
    }
}

/// The current line after each command is the one that ed has.
#[test]
fn ed_commands_without_a_line_number() {
    for (script, result) in [
        ("1d\nd\n", "3\n4\n"),
        ("4d\na\nx\n.\n", "1\n2\n3\nx\n"),
        ("2i\nx\n.\ni\ny\n.\n", "1\ny\nx\n2\n3\n4\n"),
        ("2i\n.\nc\nx\n.\n", "1\nx\n3\n4\n"),
        ("2,3s/.//\na\nx\n.\n", "1\n\n\nx\n4\n"),
    ] {
        let text = apply_ed(b"1\n2\n3\n4\n", script.as_bytes()).unwrap();
        assert_eq!(String::from_utf8(text).unwrap(), result, "{script}");
    }
    assert!(apply_ed(b"1\n2\n", b"4i\nx\n.\n").is_err());
}
