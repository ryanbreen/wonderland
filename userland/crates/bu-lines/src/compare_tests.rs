//! Random texts that are compared, changed, and made the same.
use super::{Editor, Options};
use std::io;

fn run(e: &mut Editor, line: &str) -> super::Result<()> {
    e.command(line.as_bytes(), &mut io::empty(), &mut io::sink())
}
fn lines(e: &mut Editor, file: usize) -> Vec<Vec<u8>> {
    e.there_do(file, |e| {
        (1..=e.buffer.rows())
            .map(|row| e.buffer.line(row).unwrap_or_default().to_vec())
            .collect()
    })
    .unwrap()
}
/// The numbers of Knuth's generator.
fn below(seed: &mut u64, end: usize) -> usize {
    *seed = seed
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    (*seed >> 33) as usize % end
}

#[test]
fn what_is_outside_of_the_changes_is_the_same_and_putting_them_makes_the_texts_the_same() {
    for round in 0..120 {
        let mut seed = round;
        let mut next = move |end| below(&mut seed, end);
        let mut e = Editor::new(Options {
            ex: true,
            ..Default::default()
        });
        // As the screen editor does it, which has told what the windows show.
        e.ask = true;
        let texts = 2 + next(3);
        for at in 0..texts {
            if at > 0 {
                run(&mut e, "enew!").unwrap();
            }
            let all: Vec<_> = (0..next(9))
                .map(|_| ["a", "b", "ab", " a", ""][next(5)])
                .collect();
            let list = format!("call setline(1, {all:?})").replace('"', "'");
            run(&mut e, "set hidden").unwrap();
            run(&mut e, &list).unwrap();
        }
        let how = [
            "internal,filler",
            "iwhite,linematch:9",
            "algorithm:patience",
            "indent-heuristic,linematch:60",
        ];
        run(&mut e, &format!("set diffopt={}", how[next(4)])).unwrap();
        let white = e.value("diffopt").starts_with(b"iwhite");
        let shown: Vec<_> = e.loaded().into_iter().map(|file| (file, true)).collect();
        let texts = shown.len();
        for &(file, _) in &shown {
            e.there_do(file, |e| e.set_flag("diff", true));
        }
        for step in 0..4 {
            e.compare_texts(&shown);
            let own = e.comparisons.get(&e.page_id).unwrap();
            let blocks = own.blocks.clone();
            let own = own.texts;
            let place = |file| own.iter().position(|text| *text == Some(file)).unwrap();
            let places: Vec<_> = shown.iter().map(|&(file, _)| place(file)).collect();
            let all: Vec<_> = shown.iter().map(|&(file, _)| lines(&mut e, file)).collect();
            let story = format!("round {round}, step {step}: {all:?} {blocks:?}");
            let mut at = vec![0; texts];
            for block in &blocks {
                let gaps: Vec<_> = (0..texts)
                    .map(|n| block.at[places[n]].checked_sub(at[n]))
                    .collect();
                assert!(
                    gaps[0].is_some() && gaps.iter().all(|gap| *gap == gaps[0]),
                    "{story}"
                );
                for ahead in 0..gaps[0].unwrap() {
                    let line = |n: usize| all[n][at[n] + ahead].trim_ascii_start().to_vec();
                    assert!((1..texts).all(|n| line(n) == line(0)), "{story}");
                    let line = |n: usize| all[n][at[n] + ahead].clone();
                    assert!(white || (1..texts).all(|n| line(n) == line(0)), "{story}");
                }
                assert!(block.count.iter().any(|&count| count > 0), "{story}");
                at = (0..texts).map(|n| block.end(places[n])).collect();
            }
            assert!(
                (0..texts).all(|n| all[n].len() - at[n] == all[0].len() - at[0]),
                "{story}"
            );
            // Now one of the texts gets what another one has, or changes in some other way.
            let top = place(e.number);
            // The range has the lines that are missing below the last one too.
            let from = shown[next(texts)].0;
            let whole = format!("0,{}", e.buffer.rows() + 1);
            match next(4) {
                0 if from != e.number => {
                    let said = run(&mut e, &format!("{whole}diffget {from}"));
                    let story = format!("{story}, {said:?}");
                    let same = |line: &Vec<u8>| {
                        line.iter()
                            .copied()
                            .filter(|&b| !white || b != b' ')
                            .collect()
                    };
                    let here = e.number;
                    let (one, two) = (lines(&mut e, here), lines(&mut e, from));
                    let [one, two] =
                        [one, two].map(|text| text.iter().map(same).collect::<Vec<Vec<u8>>>());
                    // Measured: no range has the lines that are missing above the first one.
                    let above = blocks.first().is_some_and(|block| block.end(top) == 0);
                    assert!(above || one == two, "{story}, from {from}: {one:?}");
                }
                1 if from != e.number => drop(run(&mut e, &format!("{whole}diffput {from}"))),
                2 => drop(run(&mut e, "undo")),
                _ => {
                    let line = next(e.buffer.rows().max(1)) + 1;
                    let line = format!("{line}{}", ["delete", "copy 0", "s/$/x/"][next(3)]);
                    let _ = run(&mut e, &line);
                }
            }
        }
    }
}

#[test]
fn a_listing_of_changes_that_says_anything_gives_only_lines_that_are_there() {
    let parts = [
        "@@ -",
        "@@",
        "1",
        "3",
        "9",
        "99999999999999999999",
        "18446744073709551615",
        ",",
        " ",
        " +",
        "a",
        "c",
        "d",
        "\n",
        "\n",
        "\n-x",
        "\n+x",
        "\n y",
        "\n<",
        "0",
    ];
    let mut seed = 5;
    for _ in 0..20_000 {
        let count = 1 + below(&mut seed, 14);
        let text: String = (0..count)
            .map(|_| parts[below(&mut seed, parts.len())])
            .collect();
        let (one, two) = (below(&mut seed, 6), below(&mut seed, 6));
        for (a, b) in super::compare::listed_changes(text.as_bytes(), one, two)
            .into_iter()
            .flatten()
        {
            assert!(
                a.start <= a.end && a.end <= one && b.start <= b.end && b.end <= two,
                "{text:?}"
            );
        }
    }
    let said = super::compare::listed_changes(b"2c2,3\n< b\n---\n> x\n> y\n4d4\n< d\n", 5, 5);
    assert_eq!(said, Some(vec![(1..2, 1..3), (3..4, 4..4)]));
}
