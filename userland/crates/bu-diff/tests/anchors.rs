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

/// Blocks in another order, one line in each `every` of them a brace.
fn blocks(count: usize, size: usize, step: usize, every: usize) -> [String; 2] {
    let block = |k: usize| -> String {
        (1..=size)
            .map(|i| {
                if i % every == 0 {
                    "}\n".into()
                } else {
                    format!("{k} {i}\n")
                }
            })
            .collect()
    };
    [1, step].map(|step| (0..count).map(|k| block(k * step % count)).collect())
}

/// The number of changed lines is that of Debian 13's diff 3.10. A search that stops at depth
/// 155 gives 1600, 2800, and 2396.
#[test]
fn moved_blocks_change_as_few_lines_as_in_the_original() {
    for (count, size, step, every, changed) in [
        (11, 100, 4, usize::MAX, 1200),
        (20, 100, 7, usize::MAX, 2400),
        (20, 100, 7, 2, 1800),
    ] {
        let [a, b] = blocks(count, size, step, every);
        let diff = compare(a.as_bytes(), b.as_bytes(), &Options::default());
        assert_eq!(
            diff.distance(),
            changed,
            "{count} blocks, a brace in {every}"
        );
    }
}
