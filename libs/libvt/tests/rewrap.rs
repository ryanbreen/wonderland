//! A window of another width: the lines of the main screen and of its history are wrapped again.
use libvt::{Color, TermEmu};

/// The rows of the history and the screen, without the empty ones at the end, and the cursor's place in them.
fn all(vt: &TermEmu) -> (Vec<String>, (usize, usize)) {
    let (cols, rows) = vt.size();
    let text = |cells: &mut dyn Iterator<Item = &libvt::Cell>| cells.map(|cell| cell.ch).collect::<String>().trim_end().to_owned();
    let mut lines: Vec<String> = vt.scrollback.lines.iter().map(|row| text(&mut row.iter())).collect();
    let (x, y) = vt.cursor();
    let cursor = (x, lines.len() + y);
    lines.extend((0..rows).map(|y| text(&mut (0..cols).map(|x| vt.cell(x, y)))));
    while lines.last().is_some_and(String::is_empty) && lines.len() > cursor.1 + 1 { lines.pop(); }
    (lines, cursor)
}

fn screen(vt: &TermEmu) -> String {
    let (cols, rows) = vt.size();
    let rows: Vec<String> = (0..rows).map(|y| (0..cols).map(|x| vt.cell(x, y).ch).collect::<String>().trim_end().to_owned()).collect();
    rows.join("/")
}

fn show(input: &str, cols: usize, rows: usize) -> TermEmu {
    let mut vt = TermEmu::new_wide(cols, rows);
    vt.feed(input.as_bytes());
    vt
}

/// Text looks as if it had been written at the new width, and at the old one it looks as before.
#[test]
fn text_is_wrapped_as_if_it_had_been_written_there() {
    let mut seed = 7u32;
    let mut next = |n: u32| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (seed >> 16) % n
    };
    for _ in 0..300 {
        let mut input = String::new();
        for line in 0..next(14) {
            if line != 0 { input.push_str("\r\n"); }
            for _ in 0..next(3) * next(20) {
                let letter = char::from(b'a' + next(26) as u8);
                match next(12) {
                    0 => input.push('界'),
                    1 => { input.push(' '); input.push(letter); }
                    2 => { input.push(letter); input.push('\u{323}'); }
                    _ => input.push(letter),
                }
            }
        }
        let (cols, rows) = (5 + next(20) as usize, 2 + next(8) as usize);
        let mut vt = show(&input, cols, rows);
        let before = (all(&vt), screen(&vt), vt.cursor());
        let other = (2 + next(40) as usize, 2 + next(10) as usize);
        vt.resize(other.0, rows);
        assert_eq!(all(&vt), all(&show(&input, other.0, rows)), "{input:?} {cols}x{rows} {other:?}");
        vt.resize(cols, rows);
        if other.0 < cols { assert_eq!((all(&vt), screen(&vt), vt.cursor()), before, "{input:?} {cols}x{rows} {other:?}"); }
        // Any way through other sizes ends in the same text, and what is typed then follows it.
        for size in [other, (3, 2), (60, 3), (cols, 1), (cols, rows)] { vt.resize(size.0, size.1); }
        assert_eq!(all(&vt), before.0, "{input:?} {cols}x{rows} {other:?}");
        vt.resize(other.0, other.1);
        vt.feed(b"xyz");
        assert_eq!(all(&vt), all(&show(&format!("{input}xyz"), other.0, other.1)), "{input:?} {cols}x{rows} {other:?}");
    }
}

/// Wherever a program left the cursor, it is on the screen in every size, and text goes there.
#[test]
fn the_cursor_stays_on_the_screen() {
    let mut vt = show("\x1b[24;61H", 80, 24);
    vt.resize(40, 24);
    assert_eq!((vt.cursor(), vt.scrollback.lines.len()), ((20, 23), 1));
    vt.feed(b"x");
    assert_eq!(vt.cell(20, 23).ch, 'x');
    for (row, column) in (1..=4).flat_map(|row| (1..=12).map(move |column| (row, column))) {
        for text in ["", "ab", "abcdefghijklmno\r\n\r\nz"] {
            for (cols, rows) in (1..=14).flat_map(|cols| (1..=5).map(move |rows| (cols, rows))) {
                let mut vt = show(&format!("{text}\x1b[{row};{column}H\x1b7"), 12, 4);
                vt.resize(cols, rows);
                let (x, y) = vt.cursor();
                assert!(x < cols && y < rows, "{text:?} {row};{column} {cols}x{rows}: {x} {y}");
                vt.feed(b"x\x1b8y");
                vt.resize(12, 4);
                vt.feed(b"z");
            }
        }
    }
}

#[test]
fn which_rows_are_on_the_screen() {
    // With room below, the rows stay where they are, and the history stays where it is.
    let mut vt = show("1\r\n2\r\n3\r\n4\x1b[H\x1b[2Jabcdef\r\n$ ", 6, 4);
    vt.scrollback.lines.push_back(vec![libvt::Cell::blank(); 6]);
    for _ in 0..3 {
        vt.resize(3, 4);
        assert_eq!((screen(&vt).as_str(), vt.cursor(), vt.scrollback.lines.len()), ("abc/def/$/", (2, 2), 1));
        vt.resize(6, 4);
        assert_eq!((screen(&vt).as_str(), vt.cursor(), vt.scrollback.lines.len()), ("abcdef/$//", (2, 1), 1));
    }
    // Without room, the first rows go to the history, and come back. A full screen stays full.
    let mut vt = show("0\r\nabcdef\r\nghijkl\r\n$", 6, 4);
    vt.resize(3, 4);
    assert_eq!((screen(&vt).as_str(), vt.scrollback.lines.len()), ("def/ghi/jkl/$", 2));
    vt.feed(b"\r\nx");
    vt.resize(6, 4);
    assert_eq!((screen(&vt).as_str(), vt.scrollback.lines.len()), ("abcdef/ghijkl/$/x", 1));
    // After a program has cleared the screen, nothing comes back to it.
    let mut vt = show("0\r\nabcdef\r\nghijkl\r\n$", 6, 4);
    vt.resize(3, 4);
    vt.feed(b"\x1b[H\x1b[2J$");
    vt.resize(6, 4);
    assert_eq!((screen(&vt).as_str(), vt.scrollback.lines.len()), ("$///", 2));
    // Who looks at the history goes on looking at the same line.
    let mut vt = show("abcdef\r\nghijkl\r\nmnopqr\r\nstuvwx\r\nyz", 6, 2);
    vt.scroll_view(2);
    for (cols, first) in [(4, "ghij"), (3, "ghi"), (6, "ghijkl")] {
        vt.resize(cols, 2);
        assert_eq!((0..cols).map(|x| vt.view_cell(x, 0).ch).collect::<String>(), first);
    }
    // Rows are only dropped when there is new output.
    let mut vt = show(&"abcdef\r\n".repeat(1000), 6, 2);
    vt.resize(1, 2);
    vt.resize(6, 2);
    assert_eq!(all(&vt).0.len(), 1001);
    vt.resize(3, 2);
    vt.feed(b"\r\n");
    assert_eq!(vt.scrollback.lines.len(), 1000);
}

/// A row that a program ended itself, or changed since, does not join the next one.
#[test]
fn what_is_one_line() {
    for (input, wider) in [
        ("abcdXY", "abcdXY//"),
        ("abcd\r\nXY", "abcd/XY/"),
        ("abcd\x1b[2;1HXY", "abcd/XY/"),
        // The end of the row was erased, written again, or moved.
        ("abcdXY\x1b[1;3H\x1b[KQ\x1b[3H", "abQ/XY/"),
        ("abcdXY\x1b[1;1Hefgh\r\n\n", "efgh/XY/"),
        ("abcdXY\x1b[1;1H\x1b[P\x1b[3H", "bcd/XY/"),
        ("abcdXY\x1b[1;2H\x1b[@\x1b[3H", "a bcXY//"),
        // The next row is another one: a line was taken away, put before it, or the screen moved down.
        ("abcdXY\r\nZ\x1b[2H\x1b[M\x1b[3H", "abcd/Z/"),
        ("abcdXY\x1b[2H\x1b[L\x1b[4H", "abcd//XY"),
        ("\x1b[3Habcd\r\x1b[4HXYZT..\x1b[H\x1bM\x1b[4H", "//abcd/XYZT"),
        // Text between margins at the sides has no lines of its own.
        ("\x1b[?69h\x1b[1;2sabcd", "ab/cd/"),
    ] {
        let mut vt = show(input, 4, 4);
        vt.resize(8, 4);
        assert_eq!(screen(&vt).strip_suffix('/').unwrap_or(&screen(&vt)), wider, "{input:?}");
    }
    let mut vt = show("abcdXY\r\nZ", 4, 4);
    assert_eq!([0, 1, 2].map(|y| vt.view_wraps(y)), [true, false, false]);
    vt.resize(5, 1);
    vt.scroll_view(2);
    assert!(vt.view_wraps(0));
    // The alternate screen's rows go on too, until the width changes and its program draws them again.
    let mut vt = show("\x1b[?1049h\x1b[HabcdXY\r\nZ", 4, 4);
    assert_eq!([0, 1, 2].map(|y| vt.view_wraps(y)), [true, false, false]);
    for cols in [8, 4] {
        vt.resize(cols, 4);
        assert!(!vt.view_wraps(0));
    }
    // The place that a wide character left empty is no text.
    let mut vt = show("abc界", 4, 2);
    assert_eq!((0..4).map(|x| vt.view_text_char(x, 0)).collect::<Vec<_>>(), [Some('a'), Some('b'), Some('c'), None]);
    vt.resize(5, 2);
    assert_eq!((screen(&vt).as_str(), vt.cursor()), ("abc界/", (4, 0)));
}

#[test]
fn colors_and_other_screens() {
    let red = |vt: &TermEmu, y| (0..vt.size().0).filter(|&x| vt.cell(x, y).bg != libvt::BG_COLOR).count();
    // What is erased to the end of a row in a color is no text, and reaches the end of any row.
    let mut vt = show("\x1b[41mab\x1b[K\x1b[m\r\n\x1b[42mc \x1b[m", 6, 3);
    for (cols, first) in [(3, 3), (10, 10), (6, 6)] {
        vt.resize(cols, 3);
        assert_eq!((screen(&vt).as_str(), red(&vt, 0), red(&vt, 1)), ("ab/c/", first, 2));
    }
    // Spaces up to the cursor are text.
    let mut vt = show("ab    ", 8, 3);
    vt.resize(4, 3);
    assert_eq!((screen(&vt).as_str(), vt.cursor()), ("ab//", (2, 1)));
    vt.feed(b"c");
    vt.resize(8, 3);
    assert_eq!(screen(&vt), "ab    c//");
    // The alternate screen is cut, and the main one behind it is wrapped.
    let mut vt = show("\x1b[31mabcdef\x1b7\x1b[m$\x1b[?1049h\x1b[Habcdef", 8, 3);
    vt.resize(4, 3);
    assert_eq!((screen(&vt).as_str(), vt.cursor()), ("abcd//", (3, 0)));
    vt.feed(b"\x1b[?1049l");
    assert_eq!((screen(&vt).as_str(), vt.cursor()), ("abcd/ef$/", (3, 1)));
    vt.feed(b"\x1b8X");
    vt.resize(8, 3);
    assert_eq!((screen(&vt).as_str(), vt.cell(6, 0).fg == vt.cell(0, 0).fg), ("abcdefX//", true));
    assert_ne!(vt.cell(0, 0).fg, Color::rgb(204, 204, 204));
}
