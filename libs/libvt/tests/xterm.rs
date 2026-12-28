//! What the entry `xterm-256color` of terminfo promises beyond the VT100, and what xterm does
//! about it: the screens and the reports are those of xterm 398 under Xvfb.
use libvt::{Color, TermEmu, BG_COLOR};

fn show(input: &str) -> TermEmu {
    let mut vt = TermEmu::new_wide(20, 8);
    vt.feed(input.as_bytes());
    vt
}

fn screen(vt: &TermEmu) -> String {
    let (cols, rows) = vt.size();
    let rows: Vec<String> = (0..rows).map(|y| (0..cols).map(|x| vt.cell(x, y).ch).collect::<String>().trim_end().to_owned()).collect();
    rows.join("\n").trim_end().to_owned()
}

fn replies(vt: &mut TermEmu) -> String { String::from_utf8(vt.replies.drain(..).collect()).unwrap() }

#[test]
fn margins_and_origin() {
    // Four rows of letters, and margins at the columns 5 to 10.
    let rows = ["a", "b", "c", "d"].map(|c| c.repeat(20)).concat() + "\x1b[?69h\x1b[5;10s";
    let row = "abcdefghijklmnopqrst\x1b[?69h\x1b[5;10s";
    for (input, expected) in [
        ("\x1b[3;6r\x1b[?6h\x1b[1;1Hx\x1b[9;9Hy\x1b[2dz\x1b[1;1H\x1b[A\x1b[Ab".into(), "\n\nb\n         z\n\n        y"),
        ("\x1b[3;6r\x1b[?6h\x1b[2;2H\x1b7\x1b[?6l\x1b8\x1b[1;1Hx".into(), "\n\nx"),
        ("\x1b[3;6r\x1b[?6h\x1b[!p\x1b[1;1Hx".into(), "x"),
        ("\x1b[?6h\x1b[3;5rx\x1b[2;4ry".into(), "\ny\nx"),
        ("\x1b[?69h\x1b[5;10s\x1b[2;5r\x1b[?6h\x1b[1;1Hx\x1b[9;9Hy\x1b[2G!".into(), "\n    x\n\n\n     !   y"),
        ("\x1b[?69h\x1b[5;10s\x1b[1;5Habcdefghijklmn".into(), "    abcdef\n    ghijkl\n    mn"),
        ("\x1b[?69h\x1b[5;10s\x1b[2;15Habcdefghijk".into(), "\n              abcdef\n    ghijk"),
        ("\x1b[?69h\x1b[5;10s\x1b[2;7Hx\r\ny\x1bEz".into(), "\n      x\n    y\n    z"),
        ("\x1b[?69h\x1b[5;10s\x1b[2;7H\x1b[9Dx\x1b[2;3H\x1b[9Dy\x1b[2;7H\x1b[99Cz".into(), "\ny   x    z"),
        ("\x1b[?69h\x1b[5;10s\x1b[?69l\x1b[1;5Habcdefgh".into(), "    abcdefgh"),
        (format!("{rows}\x1b[2S"), "aaaaccccccaaaaaaaaaa\nbbbbddddddbbbbbbbbbb\ncccc      cccccccccc\ndddd      dddddddddd"),
        (format!("{rows}\x1b[2;7H\x1b[Lx"), "aaaaaaaaaaaaaaaaaaaa\nbbbbx     bbbbbbbbbb\nccccbbbbbbcccccccccc\nddddccccccdddddddddd\n    dddddd"),
        (format!("{rows}\x1b[1;7H\x1bMx\x1b[1;2H\x1bMy"), "ayaa  x   aaaaaaaaaa\nbbbbaaaaaabbbbbbbbbb\nccccbbbbbbcccccccccc\nddddccccccdddddddddd\n    dddddd"),
        (format!("{row}\x1b[1;7H\x1b[2@\x1b[1;2H\x1b[2@"), "abcdef  ghklmnopqrst"),
        (format!("{row}\x1b[1;7H\x1b[2P"), "abcdefij  klmnopqrst"),
        // HP's Memory Lock keeps the rows above the cursor, and Unlock lets them go.
        ("1\r\n2\r\n3\r\n4\r\n5\r\n6\x1b[3;1H\x1bl\x1b[8;1H\n\n\nx".into(), "1\n2\n6\n\n\n\n\nx"),
        ("1\r\n2\r\n3\r\n4\r\n5\r\n6\x1b[3;1H\x1bl\x1bm\x1b[8;1H\n\n\nx".into(), "4\n5\n6\n\n\n\n\nx"),
        // A backward tab stops at the margin in origin mode alone.
        ("\x1b[?69h\x1b[5;15s\x1b[?6h\x1b[1;8H\x1b[ZX\x1b[1;8H\x1b[2ZY".into(), "    Y   X"),
        ("\x1b[?69h\x1b[5;10s\x1b[1;6H\x1b[ZX".into(), "X"),
        // A row that is full to its margin is that again when the cursor comes back, also without the margin.
        ("\x1b[?69h\x1b[5;10s\x1b[1;5Habcdef\x1b7\x1b8X".into(), "    abcdef\n    X"),
        ("\x1b[?69h\x1b[5;10s\x1b[1;5Habcdef\x1b7\x1b[?69l\x1b8X".into(), "    abcdef\nX"),
        // DECALN takes the margins away.
        ("ab\x1b[3;4r\x1b#8x".into(), &["E".repeat(20).as_str(); 8].join("\n").replacen('E', "x", 1)),
    ] {
        assert_eq!(screen(&show(&input)), expected, "{input:?}");
    }
    let mut vt = show("\x1b[3;6r\x1b[?6h\x1b[2;5H\x1b[6n");
    assert_eq!(replies(&mut vt), "\x1b[2;5R");
}

/// A shorter window keeps the last rows and the row of the cursor, and a taller one takes back what left.
#[test]
fn rows_leave_a_shorter_window_at_the_top() {
    let eight = "1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8";
    let mut vt = show(eight);
    vt.feed(b"\x1b7");
    vt.resize(20, 5);
    assert_eq!((screen(&vt).as_str(), vt.cursor(), vt.scrollback.lines.len()), ("4\n5\n6\n7\n8", (1, 4), 3));
    vt.resize(20, 9);
    vt.feed(b"\x1b8x");
    assert_eq!((screen(&vt).as_str(), vt.scrollback.lines.len()), ("1\n2\n3\n4\n5\n6\n7\n8x", 0));
    // Empty rows below the text go first.
    let mut vt = show("1\r\n2\r\n3\r\n4\x1b[2;1H");
    vt.resize(20, 4);
    assert_eq!((screen(&vt).as_str(), vt.cursor(), vt.scrollback.lines.len()), ("1\n2\n3\n4", (0, 1), 0));
    // The cursor stays on the screen. Rows for which that leaves no place come back too, in any steps, and
    // the prompt that a shell draws again leaves them alone.
    for steps in [&[5][..], &[7, 6, 5], &[3, 1, 4, 5]] {
        let mut vt = show(&format!("0\r\n{eight}\x1b[2;1H\x1b[31mx\x1b[m"));
        for &rows in steps { vt.resize(20, rows); }
        assert_eq!(vt.cursor(), (1, 0), "{steps:?}");
        vt.feed(b"\r\x1b[Ky");
        assert_eq!((screen(&vt).as_str(), vt.scrollback.lines.len()), ("y\n3\n4\n5\n6", 2), "{steps:?}");
        for rows in [6, 9] { vt.resize(20, rows); }
        assert_eq!((screen(&vt).as_str(), vt.cursor()), ("0\n1\ny\n3\n4\n5\n6\n7\n8", (1, 2)), "{steps:?}");
    }
    // What a program scrolls or erases away does not come back.
    for (sequence, expected) in [("\x1b[J", "1"), ("\x1b[2J", "1"), ("\x1b[5;1H\n", "1\n2\n3\n4\n5\n6"), ("\x1b[H\x1b[M", "1\n3\n4\n5\n6")] {
        let mut vt = show(&format!("{eight}\x1b[2;1H"));
        vt.resize(20, 5);
        vt.feed(sequence.as_bytes());
        vt.resize(20, 8);
        assert_eq!(screen(&vt), expected, "{sequence:?}");
    }
    // A saved place goes with its row, also into the history and back.
    let mut vt = show("1\x1b7\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8");
    vt.resize(20, 2);
    vt.feed(b"\x1b8");
    assert_eq!(vt.cursor(), (1, 0));
    vt.feed(b"\x1b[2;2H");
    vt.resize(20, 8);
    vt.feed(b"\x1b8x");
    assert_eq!(screen(&vt), "1x\n2\n3\n4\n5\n6\n7\n8");
    // Behind the alternate screen it is the same, and that one has no history.
    let mut vt = show(&format!("{eight}\x1b[?1049h\x1b[Ha\r\nb\r\nc\r\nd\r\ne\r\nf\r\ng\r\nh"));
    vt.resize(20, 5);
    assert_eq!((screen(&vt).as_str(), vt.scrollback.lines.len()), ("d\ne\nf\ng\nh", 3));
    vt.resize(20, 8);
    assert_eq!((screen(&vt).as_str(), vt.scrollback.lines.len()), ("d\ne\nf\ng\nh", 0));
    vt.feed(b"\x1b[?1049lx");
    assert_eq!(screen(&vt), "1\n2\n3\n4\n5\n6\n7\n8x");
    // A row that was in the history keeps its end, and who looks at the history goes on to.
    let mut vt = show("a long line\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8\r\n9");
    vt.scroll_view(1);
    vt.resize(6, 5);
    assert_eq!(vt.view_cell(0, 0).ch, 'a');
    vt.resize(20, 9);
    assert_eq!(screen(&vt), "a long line\n2\n3\n4\n5\n6\n7\n8\n9");
}

#[test]
fn italic_struck_and_blinking_text() {
    let vt = show("\x1b[3ma\x1b[9mb\x1b[5mc\x1b[23md\x1b[29me\x1b[25mf\x1b[3;5;9m\x1b[mg\x1b[6;3m\x1b[!ph");
    let looks: Vec<[bool; 3]> = (0..8).map(|x| vt.cell(x, 0)).map(|c| [c.italic(), c.struck(), c.blinks()]).collect();
    let (t, f) = (true, false);
    assert_eq!(looks, [[t, f, f], [t, t, f], [t, t, t], [f, t, t], [f, f, t], [f, f, f], [f, f, f], [f, f, f]]);
    assert_eq!(core::mem::size_of::<libvt::Cell>(), 16);
}

#[test]
fn marks_without_a_letter_of_their_own() {
    let vt = show("x\u{301}\u{323}\u{308}y\u{304}\u{301}q\u{303}\u{302}界\u{301}\x1b[1;4He\u{200d}\u{fe0f}");
    let marks: Vec<Vec<char>> = (0..6).map(|x| vt.marks(vt.cell(x, 0)).to_vec()).collect();
    // The third mark is dropped, `ȳ` is a letter, and the marks go with the letter that they are on.
    assert_eq!(marks, [vec!['\u{301}', '\u{323}'], vec!['\u{301}'], vec!['\u{303}', '\u{302}'], vec![], vec![], vec![]]);
    assert_eq!(screen(&vt), "x\u{233}qe");
    let vt = show("x\u{301}\x1b[1;1Hy");
    assert!(vt.marks(vt.cell(0, 0)).is_empty());
}

#[test]
fn a_letter_after_a_full_row_without_autowrap() {
    for end in ["\x1b[!pX", "\x1b[?7hX", "X"] {
        assert_eq!(screen(&show(&format!("\x1b[?7labcdefghijklmnopqrstuvwxyz{end}"))), "abcdefghijklmnopqrsX", "{end:?}");
    }
    assert_eq!(screen(&show("abcdefghijklmnopqrst\x1b[!pX")), "abcdefghijklmnopqrst\nX");
}

#[test]
fn the_mouse_is_reported_as_asked() {
    // A move, the left button down, a move with it, another in the same cell, the button up, the
    // right button with Control, and the wheel up with Alt.
    let events = [(35, false, 3), (0, false, 3), (32, false, 4), (32, false, 4), (0, true, 4), (18, false, 3), (72, false, 3)];
    for (modes, expected) in [
        ("", ""),
        ("\x1b[?1006;1000h", "\x1b[<0;4;3M\x1b[<0;5;3m\x1b[<18;4;3M\x1b[<72;4;3M"),
        ("\x1b[?1002;1006h", "\x1b[<0;4;3M\x1b[<32;5;3M\x1b[<0;5;3m\x1b[<18;4;3M\x1b[<72;4;3M"),
        ("\x1b[?1003;1006h", "\x1b[<35;4;3M\x1b[<0;4;3M\x1b[<32;5;3M\x1b[<0;5;3m\x1b[<18;4;3M\x1b[<72;4;3M"),
        ("\x1b[?1003;1000h", "\x1b[M $#\x1b[M#%#\x1b[M2$#\x1b[Mh$#"),
        ("\x1b[?1003h\x1b[?1000l", ""),
        ("\x1b[?1006;1000h\x1bc", ""),
    ] {
        let mut vt = show(modes);
        assert_eq!(vt.takes_mouse(), !expected.is_empty());
        for (event, released, x) in events { vt.mouse(event, released, x, 2); }
        assert_eq!(replies(&mut vt), expected, "{modes:?}");
    }
    // The first form cannot say a place past column 223, and the other one can.
    let mut vt = TermEmu::new(300, 2);
    vt.feed(b"\x1b[?1000h");
    vt.mouse(0, false, 223, 0);
    assert!(vt.replies.is_empty());
    vt.mouse(0, false, 222, 0);
    assert_eq!(vt.replies.drain(..).collect::<Vec<u8>>(), b"\x1b[M \xff!");
    vt.feed(b"\x1b[?1006h");
    vt.mouse(0, false, 299, 0);
    assert_eq!(replies(&mut vt), "\x1b[<0;300;1M");
}

#[test]
fn the_wheel_and_the_focus() {
    for (modes, taken, expected) in [
        ("", false, ""),
        ("\x1b[?1006;1000h", true, "\x1b[<68;1;1M\x1b[<68;1;1M"),
        ("\x1b[?1049h", true, "\x1b[A\x1b[A\x1b[A\x1b[A\x1b[A\x1b[A"),
        ("\x1b[?1049;1h", true, "\x1bOA\x1bOA\x1bOA\x1bOA\x1bOA\x1bOA"),
        ("\x1b[?1049h\x1b[?1007l", false, ""),
    ] {
        let mut vt = show(modes);
        assert_eq!((vt.wheel(2, 0, 4, 0, 0), replies(&mut vt).as_str()), (taken, expected), "{modes:?}");
        vt.focus(true);
        assert!(vt.replies.is_empty(), "nobody asked");
    }
    let mut vt = show("\x1b[?1000;1006h");
    vt.wheel(-1, 1, 0, 0, 0);
    assert_eq!(replies(&mut vt), "\x1b[<65;1;1M\x1b[<67;1;1M");
    let mut vt = show("\x1b[?1004h");
    vt.focus(true);
    vt.focus(false);
    assert_eq!(replies(&mut vt), "\x1b[I\x1b[O");
}

#[test]
fn colors_and_the_cursor_that_a_program_sets() {
    const NEW: Color = Color::rgb(0x11, 0x22, 0x33);
    let mut vt = show("\x1b[31ma\x1b]4;1;rgb:1/22/333;300;?;1;?\x1b\\\x1b[31mb\x1b[48;5;1mc\x1b]104;1\x07\x1b[0;31md");
    assert_eq!(replies(&mut vt), "\x1b]4;1;rgb:1111/2222/3333\x1b\\");
    let red = vt.cell(0, 0).fg;
    // The pen has the number of a color, and so has a saved one.
    let pen = show("\x1b[31;42m\x1b[C\x1b7\x1b[D\x1b]4;1;#112233;2;#112233\x07a\x1b[m\x1b8b\x1b]104\x07c\x1b[K");
    let green = pen.cell(3, 0).bg;
    assert_eq!([0, 1, 2].map(|x| (pen.cell(x, 0).fg, pen.cell(x, 0).bg)), [(NEW, NEW), (NEW, NEW), (red, green)]);
    assert_eq!((vt.cell(1, 0).fg, vt.cell(2, 0).bg, vt.cell(3, 0).fg, vt.cell(3, 0).bg), (NEW, NEW, red, BG_COLOR));
    assert_eq!((vt.cursor_shape(), vt.cursor_blinks(), vt.cursor_color(), vt.reversed()), (0, false, None, false));
    vt.feed(b"\x1b[5 q\x1b]12;#112233\x07\x1b[?5h");
    assert_eq!((vt.cursor_shape(), vt.cursor_blinks(), vt.cursor_color(), vt.reversed()), (3, true, Some(NEW), true));
    vt.feed(b"\x1b[4 q\x1b]12;no color\x07");
    assert_eq!((vt.cursor_shape(), vt.cursor_blinks(), vt.cursor_color()), (2, false, Some(NEW)));
    vt.feed(b"\x1b[ q\x1b]112\x07\x1b[?5l");
    assert_eq!((vt.cursor_shape(), vt.cursor_color(), vt.reversed()), (0, None, false));
}

#[test]
fn the_number_pad_sends_codes_when_asked() {
    // Without Num Lock, and with it.
    for (modes, codes) in [
        ("", [false, false]),
        ("\x1b=", [true, false]),
        ("\x1b=\x1b[?1035l", [true, true]),
        ("\x1b[?1035l", [false, false]),
        ("\x1b=\x1b>", [false, false]),
        ("\x1b[?66h", [true, false]),
        ("\x1b=\x1b[!p", [false, false]),
        ("\x1b=\x1b[?1035l\x1bc\x1b=", [true, false]),
    ] {
        let vt = show(modes);
        assert_eq!([false, true].map(|num_lock| vt.keypad_codes(num_lock)), codes, "{modes:?}");
    }
    assert_eq!(replies(&mut show("\x1b=\x1b[?66$p\x1b[?1035$p")), "\x1b[?66;1$y\x1b[?1035;1$y");
}
