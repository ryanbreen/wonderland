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

/// Four numbers take turns, and others follow them, as in the readings of an instrument. The
/// few lines at either end do not decide where the rest is split. Debian 13's diff 3.10
/// changes 6,570 lines.
#[test]
fn readings_that_drift() {
    let mut seed = 1u32;
    let mut below = |n: usize| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) as usize % n
    };
    const LINES: usize = 100_000;
    let (mut a, mut b) = (String::new(), String::new());
    for i in 0..LINES {
        let line = format!("{}\n", i * 87 / LINES + below(4));
        a += &line;
        match below(30) {
            0 => {}
            1 => b += &format!("{line}{}\n", below(87)),
            _ => b += &line,
        }
    }
    let diff = compare(a.as_bytes(), b.as_bytes(), &Options::default());
    let changed = diff.distance();
    assert!(changed < 7_000, "{changed}");
}

/// Each number comes 9 times on both sides, but a line too early the last time. A split at
/// one of the few rare lines would take 9 lines off, and the search the square of their
/// number. Debian 13's diff 3.10 changes 26,675 lines.
#[test]
fn copies_in_the_place_of_their_neighbors() {
    const KINDS: usize = 13_334;
    let row = |i: usize| format!("{i}\n");
    let a: String = (1..KINDS).map(|i| row(i + 1).repeat(8) + &row(i)).collect();
    let b: String = (1..=KINDS).map(|i| row(i).repeat(9)).collect();
    let start = std::time::Instant::now();
    let diff = compare(a.as_bytes(), b.as_bytes(), &Options::default());
    assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
    let changed = diff.distance();
    assert!(changed < 27_000, "{changed}");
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
