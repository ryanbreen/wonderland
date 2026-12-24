use bu_diff::*;

#[test]
fn repeated_anchor_between_replacements() {
    let a = "a\na\na\n}\na\na\na\n".repeat(8);
    let b = a.replace('a', "b");
    // Debian 13's diff 3.10 sets the frequent braces aside, and changes them too. Only with
    // --minimal does it keep all 8.
    for (minimal, changed) in [(false, 112), (true, 96)] {
        let options = Options {
            minimal,
            ..Default::default()
        };
        let diff = compare(a.as_bytes(), b.as_bytes(), &options);
        assert_eq!(diff.distance(), changed, "minimal={minimal}");
    }
}
