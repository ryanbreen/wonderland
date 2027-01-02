use super::{
    buffer::folds::{Fold, Level},
    Editor, Options, Result,
};
use std::io;

fn run(e: &mut Editor, line: &str) -> Result<()> {
    let result = e.command(line.as_bytes(), &mut io::empty(), &mut io::sink());
    e.update_folds();
    result
}
fn editor(text: &str) -> Editor {
    let mut e = Editor::new(Options {
        ex: true,
        ..Default::default()
    });
    e.load(b"doc", text.as_bytes(), Default::default());
    e
}
fn text(e: &Editor) -> String {
    String::from_utf8(e.buffer.bytes()).unwrap()
}

/// The folds of a list as start, end, and depth. None is empty, and each is in the one around it
/// and after the one before it.
fn walk(list: &[Fold], start: usize, len: usize, depth: usize, all: &mut Vec<[usize; 3]>) {
    let mut end = 0;
    for fold in list {
        assert!(fold.len > 0 && fold.top >= end, "{list:?}");
        end = fold.top + fold.len;
        assert!(end <= len, "{list:?} in {len}");
        all.push([start + fold.top, start + end, depth]);
        walk(&fold.inner, start + fold.top, fold.len, depth + 1, all);
    }
}
/// What the levels of the lines say, found in another way than the editor does. The outer blocks
/// that are open after the last line are none.
fn said(levels: &[Level], open: usize) -> Vec<[usize; 3]> {
    let mut all = Vec::new();
    for depth in 1..=20 {
        let mut start = None;
        for row in 0..=levels.len() {
            let here = levels.get(row).copied().unwrap_or_default();
            if usize::from(here.joined) < depth {
                all.extend(start.take().map(|start| [start, row, depth]));
                start = (usize::from(here.level) >= depth).then_some(row);
            }
        }
    }
    let (open, mut all): (Vec<_>, Vec<_>) = all
        .into_iter()
        .partition(|&[_, end, depth]| end == levels.len() && depth <= open);
    for [start, _, depth] in &mut all {
        *depth -= open
            .iter()
            .filter(|around| around[0] <= *start && around[2] < *depth)
            .count();
    }
    all.sort_unstable();
    all
}
/// Every fold tree of the text is whole, and one that the lines make has what they say.
fn check(e: &mut Editor, step: &str) {
    let window = e.window_id;
    let count = e.buffer.lines.len();
    let look = std::panic::AssertUnwindSafe(|| {
        for at in 0..e.buffer.lines.folds.len() {
            let folds = &e.buffer.lines.folds[at];
            let mut all = Vec::new();
            walk(&folds.all, 0, count, 1, &mut all);
            if folds.window != window || folds.made.is_manual() {
                continue;
            }
            all.sort_unstable();
            let open = folds.levels.last().filter(|_| folds.made.ends_blocks());
            let open = open.map_or(0, |last| super::syntax::blocks::open(last.next).into());
            assert_eq!(all, said(&folds.levels, open));
            // Reading all of the lines again changes nothing.
            let (all, levels) = (folds.all.clone(), folds.levels.clone());
            e.buffer.lines.folds[at].levels.clear();
            e.buffer.lines.folds[at].stale = Some(0..0);
            e.update_folds();
            assert_eq!(levels, e.buffer.lines.folds[at].levels);
            assert_eq!(all, e.buffer.lines.folds[at].all);
        }
    });
    if let Err(error) = std::panic::catch_unwind(look) {
        eprintln!("after {step}\n{}", text(e));
        std::panic::resume_unwind(error);
    }
}

#[test]
fn a_fold_tree_is_whole_after_each_of_100000_steps() {
    const TEXT: &str = "a {{{\n  b\n\n    c\n  d }}}\ne\n\tf {{{2\ng\n}}}\nfunc x() {\n\ty()\n}\n";
    const LINES: &[&str] = &[
        "fold",
        "fold",
        "fold",
        "foldopen",
        "foldclose",
        "foldopen!",
        "foldclose!",
        "d",
        "d 2",
        "m0",
        "m$",
        "m3",
        "m6",
        "m.",
        "t0",
        "t.",
        "y",
        "pu",
        "pu!",
        "j",
        ">",
        "<",
        "s/$/ {{{/",
        "s/$/ }}}/",
        "s/ *{{{//",
        "s/ *}}}//",
        "s/$/ {{{3/",
        "s/^/  /",
        "s/^  //",
        "s/$/ {/",
        "s/^/}/",
        "s/^/var (/",
        "s/$/ f(/",
        "s/^/)/",
        "s/.*//",
        "s/$/\\r}/",
        "norm x",
        "folddoclosed s/$/x/",
        "folddoopen d",
        "sort",
        "g/a/d",
        "g/b/m0",
        "g/c/t.",
    ];
    const ALONE: &[&str] = &[
        "set fdm=manual",
        "set fdm=indent",
        "set fdm=marker",
        "set fdm=expr",
        "set fdm=syntax",
        "set sw=2",
        "set sw=4",
        "set sw=8",
        "set ts=4",
        "set fdn=1",
        "set fdn=20",
        "set fmr&",
        "set fmr=b,d",
        "set fmr=none,here",
        "set fdi=",
        "set fdi&",
        "set fdl=0",
        "set fdl=1",
        "set fdl=9",
        "set fml=0",
        "set fml=3",
        "set nofen",
        "set fen",
        "set ft=c",
        "set ft=go",
        "set ft=python",
        "set ft=",
        "set fde=-1",
        "set fde=1",
        "set fde='='",
        "set fde='a1'",
        "set fde=len(getline(v:lnum))%3",
        "set fde=nope",
        "set fde=getline(v:lnum)=~'^$'?-1:1",
        "set fde=getline(v:lnum)=~'{'?'>1':'='",
        "set fde=getline(v:lnum)=~'}'?'<1':-1",
        "u",
        "u",
        "red",
        "undo 0",
        "e!",
        "%d",
        "1,$d|1pu",
        "earlier 3",
        "later 3",
    ];
    super::tests::with_file("fold-steps", TEXT.as_bytes(), |e, _| {
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 20) as usize % n
        };
        let mut before = Vec::new();
        for _ in 0..100_000 {
            let rows = e.buffer.rows().max(1);
            let (one, two) = (1 + next(rows), 1 + next(rows));
            let (low, high) = (one.min(two), one.max(two));
            let step = match next(12) {
                0..3 => ALONE[next(ALONE.len())].to_owned(),
                3 => "e!".to_owned(),
                4..7 => {
                    let key = b"oOcCaAvxXmMrRnNidDE"[next(19)];
                    let _ = e.fold_key(key, (low, high), next(3));
                    e.update_folds();
                    format!("z{} {low},{high}", char::from(key))
                }
                7 if next(4) == 0 => {
                    let other = 1 + next(2);
                    e.share_folds(other);
                    e.window_id = other;
                    e.update_folds();
                    format!("window {other}")
                }
                _ => {
                    let line = LINES[next(LINES.len())];
                    match next(3) {
                        0 => format!("{low}{line}"),
                        _ => format!("{low},{high}{line}"),
                    }
                }
            };
            if !step.starts_with(['z', 'w']) {
                let _ = run(e, &step);
            }
            if e.buffer.rows() > 30 {
                let _ = run(e, "13,$d");
            }
            before.push(step);
            let last = before.len().saturating_sub(12);
            check(e, &before[last..].join("\n"));
        }
    });
}

#[test]
fn a_command_takes_a_closed_fold_once() {
    const TEXT: &str = "d 1\nc 2\nb 3\na 4\ng 5\nf 6\ne 7\n";
    // What each does for the lines that it names is what it does without folds for all of the
    // lines of the fold. The last three name some that are in it with an address that counts.
    let ranges = [
        ("3,3", 3, (2, 4)),
        ("3", 1, (2, 4)),
        ("1,3", 1, (1, 4)),
        ("3,6", 1, (2, 6)),
        ("2,4", 1, (2, 4)),
        (".", 3, (2, 4)),
        ("6;.-3", 1, (6, 3)),
        ("1;.+1", 1, (1, 4)),
        (".,.+1", 3, (2, 5)),
        ("3,4+2", 1, (2, 6)),
    ];
    let lines = [
        "d",
        "y|$pu",
        "m0",
        "m$",
        "t0",
        "t$",
        "j",
        ">",
        "<",
        "s/$/!/",
        "&&",
        "~",
        "norm A!",
        "!cat -n",
        "sort",
        "ce 9",
        "ri 9",
        "le 2",
        "c|new",
        "a|new",
        "co$",
        "w! >>/dev/null|$d",
        "ret! 4",
        "All",
        "=|1d",
        "p|1d",
        "nu|1d",
        "l|1d",
        "#|1d",
        "z1|1d",
        "r /dev/null",
        "call append(line('.'), a:firstline)",
        "d 2",
        "> 2",
        "j 2",
        "y 2|$pu",
        "s/$/!/ 2",
    ];
    for (range, dot, (low, high)) in ranges {
        for line in lines {
            // One address is not a range for the commands that make no use of folds.
            let alone = !range.contains([',', ';'])
                && ["norm", "All", "call"]
                    .iter()
                    .any(|name| line.starts_with(name));
            let (low, high) = if alone { (3, 3) } else { (low, high) };
            let both = [Some(range), None].map(|range| {
                let mut e = editor(TEXT);
                let _ = run(
                    &mut e,
                    "com! -range All call append('$', '<line1> <line2>')",
                );
                let _ = run(&mut e, "1s/1/1/");
                if range.is_some() {
                    run(&mut e, "2,4fold").unwrap();
                }
                let _ = run(&mut e, "/zzz/");
                // A closed fold hides its lines from the cursor of a command that has no range.
                e.buffer.dot = dot;
                let result = run(
                    &mut e,
                    &match range {
                        Some(range) => format!("{range}{line}"),
                        None => format!("{low},{high}{line}"),
                    },
                );
                e.update_folds();
                for folds in &e.buffer.lines.folds {
                    walk(&folds.all, 0, e.buffer.lines.len(), 1, &mut Vec::new());
                }
                let after = text(&e);
                let _ = run(&mut e, "undo 1");
                assert_eq!(text(&e), TEXT, "{range:?} {line}");
                (result, after)
            });
            assert_eq!(both[0], both[1], "{range} {line}");
        }
    }
    // These have a use for each line.
    for (range, dot, after) in [
        ("3,3", 1, "d 1\nc 2\nb 3!\na 4\ng 5\nf 6\ne 7\n"),
        ("3", 1, "d 1\nc 2\nb 3!\na 4\ng 5\nf 6\ne 7\n"),
        ("1,3", 1, "d 1\nc 2!\nb 3!\na 4\ng 5\nf 6\ne 7\n"),
        ("3,3+1", 1, "d 1\nc 2\nb 3!\na 4!\ng 5\nf 6\ne 7\n"),
        ("4;+3", 1, "d 1\nc 2\nb 3\na 4!\ng 5\nf 6\ne 7\n"),
        ("", 3, "d 1\nc 2!\nb 3!\na 4!\ng 5\nf 6\ne 7\n"),
    ] {
        let mut e = editor(TEXT);
        run(&mut e, "2,4fold").unwrap();
        e.buffer.dot = dot;
        run(&mut e, &format!("{range}folddoclosed s/$/!/")).unwrap();
        assert_eq!(text(&e), after, "{range}");
    }
}

#[test]
fn no_address_ends_the_editor() {
    let named = super::more::COMMANDS.iter().map(|(name, ..)| *name);
    let letters = "a c d g i j k l m n p r s t u v w x y z ! # & * < = > @ ~".split(' ');
    // These end it, wait for keys, or write files that have a name. The program of :grep reads the
    // input of the test when it gets no pattern.
    let apart = |name: &&str| {
        ![
            "q", "w", "x", "sav", "up", "mk", "sus", "st", "sh", "cq", "pres", "rec", "red", "cd",
            "ch", "lcd", "lch", "helpt", "tc", "e", "so", "ru", "sil", "sleep", "sl", "gr", "lgr",
        ]
        .iter()
        .any(|start| name.starts_with(start))
    };
    let huge = "9223372036854775807";
    let ranges = [
        "0",
        "0,0",
        "0,1",
        "0,$",
        "$+1",
        "1,$+1",
        "$+1,$+2",
        "3,1",
        "0;0",
        "0;1",
        "2,0",
        "-9",
        ".-9,.",
        "'<,'>",
        huge,
        "1,18446744073709551615",
        "18446744073709551615",
        "99999999999999999999",
        "1,99999999999999999999",
        "0,0-1",
        "$;+9",
        "9223372036854775807+9223372036854775807",
        ".+18446744073709551615",
        "%",
        "0;-1",
    ];
    let mut names: Vec<&str> = named.chain(letters).filter(apart).collect();
    names.dedup();
    for text in ["", "one\ntwo\nthree\n"] {
        for name in &names {
            for range in ranges {
                for args in ["", " 0", " 18446744073709551615", " s/$/x/"] {
                    let mut e = editor(text);
                    // Words that :spellgood takes go to no file of the user.
                    let _ = run(&mut e, "set runtimepath=");
                    let _ = run(&mut e, "1,2fold");
                    let line = format!("{range}{name}{args}");
                    let tried = std::panic::AssertUnwindSafe(|| run(&mut e, &line));
                    assert!(std::panic::catch_unwind(tried).is_ok(), "{line} {text:?}");
                    check(&mut e, &line);
                }
            }
        }
    }
}
