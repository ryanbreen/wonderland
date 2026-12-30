//! All boxes with random texts, options, sizes, and keys, down to a window of one column.
use crate::{
    ask_first,
    look::Look,
    options::{self, Run},
    page::Page,
    press,
};
use bu_boxes::{Area, Grid, Key, Style};
use std::{ffi::OsString, os::unix::ffi::OsStringExt};

const ROUNDS: u64 = 10_000;

/// The numbers of Knuth's generator, whose upper bits are the better ones.
struct Random(u64);

impl Random {
    fn below(&mut self, end: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % end
    }

    fn one<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.below(of.len())]
    }

    /// Letters, wide ones, marks, blanks, controls, and what is no character.
    fn text(&mut self, most: usize) -> Vec<u8> {
        const PARTS: [&[u8]; 16] = [
            b"a",
            b"word",
            b"OK",
            b" ",
            b"  ",
            b"\t",
            b"\n",
            b"\\n",
            b"\\",
            "\u{65e5}\u{672c}".as_bytes(),
            "\u{e9}".as_bytes(),
            "e\u{301}".as_bytes(),
            "\u{301}".as_bytes(),
            "\u{202e}".as_bytes(),
            b"\xff",
            b"\x1b",
        ];
        let count = self.below(most + 1);
        (0..count).flat_map(|_| self.one(&PARTS)).copied().collect()
    }

    fn size(&mut self) -> Vec<u8> {
        let size = match self.below(8) {
            0 | 1 => 0,
            2 => 99_999,
            _ => self.below(40),
        };
        size.to_string().into_bytes()
    }
}

/// The command line of a box.
fn command(random: &mut Random, name: &str) -> Vec<OsString> {
    const FLAGS: [&str; 9] = [
        "--fb",
        "--fb",
        "--scrolltext",
        "--topleft",
        "--nocancel",
        "--defaultno",
        "--notags",
        "--noitem",
        "--separate-output",
    ];
    const LABELS: [&str; 5] = [
        "--title",
        "--ok-button",
        "--cancel-button",
        "--yes-button",
        "--default-item",
    ];
    let mut words: Vec<Vec<u8>> = Vec::new();
    for _ in 0..random.below(4) {
        words.push(random.one(&FLAGS).into());
    }
    for _ in 0..random.below(3) {
        words.push(random.one(&LABELS).into());
        words.push(random.text(6));
    }
    words.push(format!("--{name}").into_bytes());
    words.push(random.text(30));
    words.extend([random.size(), random.size()]);
    let is_list = matches!(name, "menu" | "checklist" | "radiolist");
    match name {
        "gauge" => words.push(random.below(101).to_string().into_bytes()),
        "inputbox" | "passwordbox" => words.push(random.text(20)),
        _ if is_list => words.push(random.size()),
        _ => {}
    }
    for _ in 0..if is_list { 1 + random.below(9) } else { 0 } {
        words.extend([random.text(4), random.text(9)]);
        if name != "menu" {
            words.push(random.one(&["on", "off"]).into());
        }
    }
    words.into_iter().map(OsString::from_vec).collect()
}

fn key(random: &mut Random) -> Key {
    match random.below(18) {
        0 | 1 => Key::Down,
        2 => Key::Up,
        3 | 4 => Key::Right,
        5 => Key::Left,
        6 => Key::PageDown,
        7 => Key::PageUp,
        8 => Key::Home,
        9 => Key::End,
        10 => Key::Delete,
        11 => Key::Backspace,
        12 => Key::Modified(Box::new(Key::Byte(b'\t')), 1),
        13 => Key::Paste(random.text(9)),
        14 => Key::Byte(b'\t'),
        _ => Key::Byte(random.one(b" abzgw0\x01\x02\x05\x06\x0b\x15\xe6\x97\xa5")),
    }
}

/// What is outside of a box and its shadow stays as it was.
fn keeps_outside(area: Area, mut now: Grid) -> bool {
    let blank = Grid::new(now.rows, now.columns, Style::PLAIN);
    let own = Area::new(area.top, area.left, area.rows + 1, area.columns + 1);
    now.take(own, &blank);
    (now.cursor, now.cursor_shown) = (blank.cursor, blank.cursor_shown);
    now == blank
}

#[test]
fn every_box_has_room_for_everything() {
    const NAMES: [&str; 10] = [
        "msgbox",
        "yesno",
        "infobox",
        "inputbox",
        "passwordbox",
        "textbox",
        "menu",
        "checklist",
        "radiolist",
        "gauge",
    ];
    let mut shown = 0;
    for round in 0..ROUNDS {
        let mut random = Random(round);
        random.below(1);
        let words = command(&mut random, NAMES[round as usize % NAMES.len()]);
        let look = Look::new(random.below(4) > 0);
        let Ok(Run::Box(wanted)) = options::read(words.iter().cloned()) else {
            // An item can have other parts with these options.
            continue;
        };
        shown += 1;
        let text = random.text(60);
        let mut size = (0, 0);
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut page = Page::new(*wanted, &text);
            for step in 0..2 {
                size = match random.below(8) {
                    0 => (1 + random.below(3), 1 + random.below(90)),
                    1 => (1 + random.below(30), 1 + random.below(4)),
                    2 => (1 + random.below(24), 1 + random.below(60)),
                    _ => (1 + random.below(12), 1 + random.below(30)),
                };
                page.arrange(size.0, size.1);
                if step == 0 {
                    ask_first(&mut page);
                }
                for _ in 0..3 {
                    let mut grid = Grid::new(size.0, size.1, Style::PLAIN);
                    page.draw(&mut grid, &look);
                    let area = page.area().expect("a place");
                    assert!(keeps_outside(area, grid), "outside of {area:?}");
                    if press(&mut page, key(&mut random)).is_some() {
                        page.pressed = random.below(2) == 0;
                    }
                }
            }
        }));
        assert!(done.is_ok(), "round {round}, {size:?}: {words:?}");
    }
    assert!(shown > ROUNDS / 2, "{shown}");
}
