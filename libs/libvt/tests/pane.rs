//! What a pane of a multiplexer asks of the emulator.
use libvt::{Cell, Drawn, Ink, Notice, Rare, Rows, TermEmu};

fn text<'a>(cells: impl IntoIterator<Item = &'a Cell>) -> String { cells.into_iter().map(|cell| cell.ch).collect::<String>().trim_end().to_owned() }

#[test]
fn rows_leave_in_order_and_once() {
    let mut vt = TermEmu::new_pane(10, 3);
    let mut seen = Vec::new();
    let mut spare = Rows::default();
    for n in 0..500 {
        vt.feed(format!("{n}\r\n").as_bytes());
        if n % 7 == 0 {
            spare = vt.left_rows(spare);
            seen.extend(spare.iter().map(text));
            spare.clear();
        }
    }
    seen.extend(vt.left_rows(spare).iter().map(text));
    assert_eq!(seen, (0..498).map(|n| n.to_string()).collect::<Vec<_>>());
    let screen: Vec<String> = vt.main().cells.chunks_exact(10).map(text).collect();
    assert_eq!(screen, ["498", "499", ""]);
    // A cleared screen goes to the history too, and the other screen never does.
    vt.feed(b"\x1b[H\x1b[J");
    assert_eq!(vt.left_rows(Rows::default()).iter().map(text).collect::<Vec<_>>(), ["498", "499"]);
    vt.feed(b"\x1b[?1049ha\r\nb\r\nc\r\nd\r\n");
    assert!(vt.left_rows(Rows::default()).is_empty());
}

#[test]
fn joined_characters_take_one_place() {
    let mut vt = TermEmu::new_pane(20, 2);
    vt.feed("👩\u{200d}💻🇺🇸e\u{301}!".as_bytes());
    let cells: Vec<Cell> = vt.main().cells[..6].to_vec();
    assert_eq!((cells[0].ch, cells[2].ch, cells[4].ch, cells[5].ch), ('👩', '🇺', 'e', '!'));
    assert_eq!(vt.rare(&cells[0]).marks[..2], ['\u{200d}', '💻']);
    assert_eq!(vt.rare(&cells[4]).marks[0], '\u{301}');
}

#[test]
fn a_look_that_begins_anew_keeps_its_line() {
    let mut vt = TermEmu::new_pane(20, 2);
    vt.feed(b"\x1b[4:3ma\x1b[0;1;4:3mb\x1b[0;4:3;38mc\x1b[0md");
    assert_eq!([0, 1, 2, 3].map(|x| vt.rare(&vt.row(0)[x]).line), [3, 3, 3, 0]);
}

#[test]
fn a_program_is_heard() {
    let mut vt = TermEmu::new_pane(20, 2);
    vt.feed(b"\x1b]2;name\x07\x1b]52;c;YWJj\x1b\\\x07");
    let notices = vt.notices();
    assert!(matches!(&notices[..], [Notice::Title(title), Notice::Clipboard(..), Notice::Bell] if title == b"name"));
    assert!(vt.notices().is_empty());
}

#[test]
fn a_title_put_aside_comes_back() {
    let mut vt = TermEmu::new_pane(20, 2);
    vt.set_title("host");
    vt.feed(b"\x1b[22;2t\x1b]2;file - vi\x07\x1b[23;2t");
    assert!(matches!(&vt.notices()[..], [Notice::Title(_), Notice::Title(title)] if title == b"host"));
}

#[test]
fn a_pane_forgets_its_oldest_links() {
    let mut vt = TermEmu::new_pane(20, 2);
    let mut link = |text: &str| {
        vt.feed(format!("\r\x1b]8;{text}\x1b\\x").as_bytes());
        let number = vt.rare(&vt.row(0)[0]).link;
        (number, [1, number].map(|number| vt.link(number).map(|(_, address)| address.len())))
    };
    assert_eq!(link("id=a;http://a"), (1, [Some(8); 2]));
    assert_eq!(link("id=a;http://a").0, 1);
    // Without a name, each one is another link.
    assert_eq!((link(";http://a").0, link(";http://a").0), (2, 3));
    for n in 0..20_000 { link(&format!(";http://{n}")); }
    assert_eq!(link("id=a;http://a"), (20_004, [None, Some(8)]));
    // Long ones go sooner.
    let long = "x".repeat(1 << 19);
    for _ in 0..64 { link(&format!(";{long}")); }
    assert_eq!(link("id=a;http://a").0, 20_069);
}

/// A list of rare looks that is full begins anew with those that are left. Each cell and each pen keeps its look then.
#[test]
fn looks_keep_their_cells_when_their_list_begins_anew() {
    let mut vt = TermEmu::new_pane(8, 3);
    let line = |vt: &TermEmu, x: usize| vt.rare(&vt.row(1)[x]).line;
    // A pen that is saved on each screen, one that is on the main one, and text of two of them.
    vt.feed(b"\x1b[2H\x1b[4:3mab\x1b7\x1b[0;4:4mc\x1b[?1049h\x1b[2H\x1b[0;4:5ma\x1b7\x1b[0;4:2mb");
    // As many pictures as it takes, each of which is another look. Then a row that is full goes on, which is one too.
    for _ in 0..70 {
        vt.feed(b"\x1b7\x1b[3H");
        vt.feed("\x1bPq@\x1b\\\x1b[3H".repeat(999).as_bytes());
        vt.feed(b"\x1b8\x1b[2;2Hbbbbbbb\x1b[2;2H\x1b7");
        vt.forget_pictures();
        assert_eq!([1, 2, 7].map(|x| line(&vt, x)), [2; 3]);
        assert_eq!(vt.strips().len(), 2);
    }
    let (anew, count) = vt.rare_count();
    assert_eq!(anew, 1);
    assert!(!vt.looks_as_with((0, 0)) && vt.looks_as_with((1, count)));
    vt.feed(b"\x1b8c");
    assert_eq!(line(&vt, 1), 2);
    vt.feed(b"\x1b[?1049l\x1b[2;4Hd");
    assert_eq!([0, 1, 2, 3].map(|x| line(&vt, x)), [3, 3, 4, 4]);
    vt.feed(b"\x1b8e");
    assert_eq!(line(&vt, 2), 3);
}

/// The same while a screen of another size is made of what its owner kept.
#[test]
fn looks_keep_the_cells_that_are_being_made() {
    let mut vt = TermEmu::new_pane(4, 2);
    let drawn = |line: u8, link: u32| Drawn {
        ch: 'x', fg: Ink::Default, bg: Ink::Default, bold: false, faint: false, italic: false, struck: false, blinks: false, inverse: false, underline: true,
        rare: Rare { line, link, ..Rare::default() },
    };
    let mut made = Vec::new();
    vt.add_cell(&drawn(3, 0), &mut made);
    vt.add_cell(&drawn(4, 0), &mut made);
    // Cells that go nowhere leave their looks in the list.
    for link in 1..70_000 { vt.add_cell(&drawn(0, link), &mut made); made.truncate(2 + usize::from(link < 10)); }
    vt.continue_last(&mut made);
    assert_eq!(vt.rare_count().0, 1);
    made.resize(4 * 2, libvt::unwritten());
    vt.refit(4, 2, made, (0, 0));
    assert_eq!([0, 1].map(|x| vt.rare(&vt.row(0)[x]).line), [3, 4]);
}

/// A picture needs a row beside that of the cursor after it.
#[test]
fn a_pane_without_room_has_no_picture() {
    for (w, h) in [(1, 1), (20, 1), (1, 2), (20, 2)] {
        let mut vt = TermEmu::new_pane(w, h);
        vt.feed(b"\x1bPq~\x1b\\\x1bP0;1q\"1;1;99999;99999#1!99999~-~\x1b\\");
        assert_eq!(vt.strips().len(), h - 1);
    }
}
