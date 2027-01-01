//! Random lists and texts, and files that something damaged.
use super::{
    check::{Before, Checker},
    list::{folded, List},
    suggest::{Method, Wanted},
    unpacked,
    word::Word,
    HEAD,
};
use std::{
    collections::HashSet,
    rc::Rc,
    time::{Duration, Instant},
};

const AFF: &str = "SET UTF-8\nTRY esianrt\nFLAG long\nMIDWORD '\nREP 2\nREP f ph\nREP alot a_lot\n\
    MAP 1\nMAP aàá\nNEEDAFFIX Xx\nKEEPCASE Kk\nRARE Rr\nBAD Bb\nCOMPOUNDFLAG Cc\nCOMPOUNDMIN 2\n\
    COMPOUNDRULE AaBa*Cc\nCIRCUMFIX Ci\nPFX Pa Y 2\nPFX Pa 0 un .\nPFX Pa a re/Sa a\n\
    SFX Sa Y 3\nSFX Sa y ies/Sb [^aeiou]y\nSFX Sa 0 s [^y]\nSFX Sa ab 's .\n\
    SFX Sb N 2\nSFX Sb 0 ly .\nSFX Sb e ing/Pa e\nSAL A 0\nSAL CH(AO)^ K\nSAL B P\nSAL followup 1\n";
const DIC: &str =
    "9\nparty/SaPa\nable/PaSbCc\nmake/SbCcRr\nNASA/KkSa\nnaïve/Sa\nstray/BbCc\nab/SaPaXx\n\
    don't\n'tis\nad-hoc/CcSa\n";
const WORDS: &str = "/encoding=utf-8\n/regions=usgb\nword\nColor/1\ncolour/2\nseldom/?\nwrng/!\nKeep/=\net al.\nx-ray/=?12\n";

/// The numbers of Knuth's generator.
struct Random(u64);
impl Random {
    fn below(&mut self, end: usize) -> usize {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005);
        self.0 = self.0.wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % end
    }
    fn one<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.below(of.len())]
    }
    /// A text with some bytes and lines changed, taken away, doubled, or put elsewhere.
    fn damaged(&mut self, text: &[u8]) -> Vec<u8> {
        let mut text = text.to_vec();
        for _ in 0..1 + self.below(6) {
            if text.is_empty() {
                break;
            }
            let at = self.below(text.len());
            let to = text.len().min(at + 1 + self.below(12));
            match self.below(6) {
                0 => text[at] = self.one(b" \n/0129*?()[]^.<-\xff\xc3aZ'\0"),
                1 => drop(text.drain(at..to)),
                2 => {
                    let part = text[at..to].to_vec();
                    let place = self.below(text.len());
                    text.splice(place..place, part.repeat(1 + self.below(4)));
                }
                3 => text.truncate(at),
                4 => text.insert(at, self.one(b"\n /*?SaCc9")),
                _ => {
                    let mut lines: Vec<_> = text.split(|b| *b == b'\n').collect();
                    let (one, other) = (self.below(lines.len()), self.below(lines.len()));
                    lines.swap(one, other);
                    text = lines.join(&b'\n');
                }
            }
        }
        text
    }
}

fn pair(aff: &[u8], dic: &[u8]) -> List {
    let mut list = List::default();
    list.read_affixes(("a", aff), ("d", dic), 0, false, &mut |_| {})
        .unwrap();
    list
}
fn plain(words: &[u8]) -> List {
    let mut list = List::default();
    list.read_words("w", words, false, &mut |_| {}).unwrap();
    list
}
fn checker(lists: Vec<List>, camel: bool) -> Checker {
    let capital = super::end_of(br#"[.?!]\_[\])'"\t ]\+"#);
    let lists = lists
        .into_iter()
        .map(|list| (Rc::new(list), 0xff))
        .collect();
    Checker::new(lists, camel, false, capital)
}

#[test]
fn every_word_that_a_list_makes_is_found_in_it() {
    let mut random = Random(5);
    for _ in 0..200 {
        // Rules and words of few letters, so that they meet.
        let letters = |random: &mut Random, most: usize| -> String {
            (0..random.below(most + 1))
                .map(|_| random.one(&['a', 'b', 'B', 'é']))
                .collect()
        };
        let mut aff = "SET UTF-8\n".to_owned();
        for flag in ["A", "B", "C", "D"] {
            let kind = random.one(&["SFX", "PFX"]);
            aff += &format!("{kind} {flag} {} 2\n", random.one(&["Y", "N"]));
            for _ in 0..2 {
                let (strip, add) = (letters(&mut random, 1), letters(&mut random, 2));
                let zero = |text: String| {
                    if text.is_empty() {
                        "0".to_owned()
                    } else {
                        text
                    }
                };
                let more = random.one(&["", "/A", "/CD"]);
                let when = if strip.is_empty() {
                    ".".to_owned()
                } else {
                    strip.clone()
                };
                aff += &format!("{kind} {flag} {} {}{more} {when}\n", zero(strip), zero(add));
            }
        }
        let mut dic = "8\n".to_owned();
        for _ in 0..8 {
            dic += &format!(
                "a{}/{}\n",
                letters(&mut random, 3),
                random.one(&["A", "AB", "BCD", "C"])
            );
        }
        let list = pair(aff.as_bytes(), dic.as_bytes());
        for part in &list.parts {
            for at in 0..part.len() {
                part.forms(at, &mut |form| {
                    let mut found = false;
                    part.look_up(&folded(form.text), &mut |one| {
                        found |= one.text == form.text && one.marks == form.marks;
                    });
                    assert!(
                        found,
                        "{} {at} {:?} {:?} {:?} is not found in\n{aff}\n{dic}",
                        form.text, form.prefix, form.suffix, form.sets
                    );
                });
            }
        }
    }
}

#[test]
fn a_line_that_is_read_fast_says_the_same_as_with_care() {
    let mut random = Random(9);
    let aff = "SET UTF-8\nSFX A Y 1\nSFX A 0 's .\nRARE R\n";
    let dic = "9\ndog/A\ndon't\n'tis\nad-hoc\nTim/A\nfox/R\nthe\nUSA\nx.y\n";
    let mut fast = checker(vec![pair(aff.as_bytes(), dic.as_bytes())], false);
    let mut careful = checker(vec![pair(aff.as_bytes(), dic.as_bytes())], false);
    (fast.simple, careful.simple) = (true, false);
    let words = [
        "dog", "Dog's", "don't", "'tis", "ad-hoc", "ad", "Tim's", "tim", "fox", "the", "The",
        "USA", "x.y", "12",
    ];
    let between = [" ", ". ", "  ", "! ", ") ", "-", "'", ".", "\t"];
    let mut good = 0;
    for _ in 0..20_000 {
        let line: String = (0..random.below(5))
            .map(|_| [random.one(&words), random.one(&between)].concat())
            .collect();
        let last: String = [random.one(&words), random.one(&between)].concat();
        let before = random.one(&[
            Before::Nothing,
            Before::Start,
            Before::Line(last.as_bytes()),
        ]);
        let found = fast.read(line.as_bytes(), None, before);
        good += usize::from(found.is_empty());
        let slow = careful.read(line.as_bytes(), None, before);
        assert_eq!(found, slow, "{line:?} after {last:?}");
    }
    assert!(good > 1000, "{good}");
}

#[test]
fn files_that_something_damaged_and_long_lines_end_nothing() {
    let start = Instant::now();
    let mut random = Random(1);
    let packed = |words: &[u8], aff: &[u8], dic: &[u8]| {
        let heads = [
            format!("regions usgb\nwords 0 0 {} 0\n", words.len()),
            format!("affixes 1 0 {} {}\n", aff.len(), dic.len()),
        ];
        [
            HEAD,
            heads[0].as_bytes(),
            words,
            heads[1].as_bytes(),
            aff,
            dic,
        ]
        .concat()
    };
    let whole = packed(WORDS.as_bytes(), AFF.as_bytes(), DIC.as_bytes());
    assert_eq!(unpacked(b"", &whole).unwrap().parts.len(), 2);
    let texts = [
        "partys Unmaking the colour. et  al.",
        "ad-hocable aBable9 naïvelys",
        "ablemakepartyablestray x-ray'tis",
    ];
    for round in 0..1500 {
        let mut lists = Vec::new();
        let (aff, dic) = (
            random.damaged(AFF.as_bytes()),
            random.damaged(DIC.as_bytes()),
        );
        let mut list = List::default();
        if list
            .read_affixes(("", &aff), ("", &dic), 0, false, &mut |_| {})
            .is_ok()
        {
            lists.push(list);
        }
        let mut list = List::default();
        if list
            .read_words("", &random.damaged(WORDS.as_bytes()), false, &mut |_| {})
            .is_ok()
        {
            lists.push(list);
        }
        lists.extend(unpacked(b"", &random.damaged(&whole)));
        let checker = checker(lists, round % 2 > 0);
        for text in texts {
            let text = random.damaged(text.as_bytes());
            let found = checker.read(&text, Some(texts[0].as_bytes()), Before::Line(&text));
            for one in &found {
                assert!(
                    one.from < one.to && one.to <= text.len(),
                    "{one:?} in {text:?}"
                );
            }
            let text = Word::read(&text, usize::MAX);
            let end = (0..text.len()).find(|at| !text.is_letter(*at));
            let end = end.unwrap_or(text.len()).min(120);
            let hints = checker.hints(&Wanted {
                text: &text,
                end,
                capital: false,
                most: 9,
                method: random.one(&[Method::Best, Method::Fast]),
                limit: Some(Duration::from_millis(20)),
            });
            let words: HashSet<_> = hints.iter().map(|hint| (&hint.text, hint.len)).collect();
            assert!(
                words.len() == hints.len() && hints.len() < 10,
                "{} {}",
                hints.len(),
                text.typed(0..text.len())
            );
        }
    }
    let long = checker(
        vec![
            pair(AFF.as_bytes(), DIC.as_bytes()),
            plain(WORDS.as_bytes()),
        ],
        true,
    );
    for part in ["aB", "a", "able", "9", "' ", "a'", "et ", ".  ", "é", "aB9"] {
        let line = part.repeat(100_000 / part.len());
        long.read(line.as_bytes(), None, Before::Nothing);
    }
    assert!(
        start.elapsed() < Duration::from_secs(60),
        "{:?}",
        start.elapsed()
    );
}
