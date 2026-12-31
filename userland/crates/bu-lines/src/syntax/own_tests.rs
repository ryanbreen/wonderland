//! Rules for the colors that are made up at random, and damaged: nothing of them may end the editor
//! or keep it busy, and what it says of a text covers no byte that is not there.
use crate::{Editor, Options};
use std::{
    io,
    time::{Duration, Instant},
};

/// The numbers of Knuth's generator, whose upper bits are the better ones.
struct Random(u64);
impl Random {
    fn below(&mut self, end: usize) -> usize {
        let next = self.0.wrapping_mul(6_364_136_223_846_793_005);
        self.0 = next.wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % end
    }
    fn one<'a>(&mut self, of: &[&'a str]) -> &'a str {
        of[self.below(of.len())]
    }
}

const KINDS: &[&str] = &[
    "match GA ",
    "match GB ",
    "region GA ",
    "region GC ",
    "keyword GB ",
    "cluster CA ",
];
const PIECES: &[&str] = &[
    "/a/ ",
    "/$/ ",
    "/^/ ",
    "/\\n/ ",
    "/a\\zs/ ",
    "/\\(a*\\)*b/ ",
    "/漢/ ",
    "start=/a/ ",
    "start=/^/ ",
    "start=/$/ ",
    "start=/\\z(.*\\)/ ",
    "end=/\\z1/ ",
    "end=/$/ ",
    "end=/b/ ",
    "end=/\\n/ ",
    "end=/^/ ",
    "skip=/./ ",
    "skip=/$/ ",
    "start=/a/ms=e+9999999999 ",
    "end=/b/me=s-9999999999 ",
    "start=/a/lc=3 ",
    "start=/a/rs=e-2 ",
    "end=/b/re=s+3 ",
    "contained ",
    "contains=ALL ",
    "contains=GA,GB ",
    "contains=@CA ",
    "contains=CONTAINED ",
    "containedin=ALL ",
    "containedin=GA ",
    "nextgroup=GB ",
    "nextgroup=GA,@CA ",
    "skipnl ",
    "skipwhite ",
    "skipempty ",
    "transparent ",
    "keepend ",
    "extend ",
    "excludenl ",
    "oneline ",
    "fold ",
    "conceal ",
    "cchar=漢 ",
    "concealends ",
    "matchgroup=GA ",
    "matchgroup=NONE ",
    "a ",
    "ab[c] ",
    "add=@CA ",
    "/a",
    "start=",
    "=",
    "漢 ",
];
const OTHERS: &[&str] = &[
    "syn sync fromstart",
    "syn sync minlines=2",
    "syn sync ccomment GA",
    "syn conceal on",
    "syn case ignore",
    "syn foldlevel minimum",
    "syn spell toplevel",
    "syn clear GA",
    "syn iskeyword @,(",
    "normal! dd",
    "normal! yyP",
    "call setline(2, '')",
    "call append(1, ['a漢b', '', 'ab ab'])",
    "undo",
    "setlocal foldmethod=syntax",
];

fn text(random: &mut Random) -> String {
    let some = |_| {
        random.one(&[
            "a", "b", "c", " ", "(", "\t", "漢", "\\", "\n", "\n", "e\u{301}",
        ])
    };
    (0..60).map(some).collect()
}

#[test]
fn random_and_damaged_rules_end_soon_and_stay_in_the_text() {
    for seed in 0..400 {
        let mut random = Random(seed);
        let mut e = Editor::new(Options {
            ex: true,
            ..Default::default()
        });
        e.load(b"doc", text(&mut random).as_bytes(), Default::default());
        let start = Instant::now();
        let mut story = Vec::new();
        for _ in 0..14 {
            let mut line = random.one(OTHERS).as_bytes().to_vec();
            if random.below(4) > 0 {
                line = [b"syn ", random.one(KINDS).as_bytes()].concat();
                for _ in 0..random.below(7) {
                    line.extend_from_slice(random.one(PIECES).as_bytes());
                }
                if random.below(3) == 0 {
                    let at = random.below(line.len());
                    match random.below(3) {
                        0 => line.truncate(at),
                        1 => line[at] = random.below(256) as u8,
                        _ => drop(line.remove(at)),
                    }
                }
            }
            story.push(String::from_utf8_lossy(&line).into_owned());
            // Most of them are errors.
            let _ = e.command(&line, &mut io::empty(), &mut io::sink());
            e.update_folds();
        }
        let name = e.colored().unwrap_or_default().to_owned();
        for row in 1..=e.buffer.len() {
            let len = e.buffer.line(row).map_or(0, <[u8]>::len);
            let mut last = 0;
            for span in e.buffer.kinds(&name, row, 3000) {
                let (from, to) = (span.from as usize, span.to as usize);
                assert!(last <= from && from <= to && to <= len, "{seed}: {story:?}");
                last = to;
            }
        }
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "{seed}: {story:?}"
        );
    }
}
