use libvt::{Color, TermEmu};

struct Row {
    name: &'static str,
    input: &'static [u8],
    lines: [&'static str; 2],
    cursor: (usize, usize),
    attributes: &'static [(usize, usize, Color, Color, bool)],
}

const FG: Color = Color::rgb(204, 204, 204);
const BG: Color = Color::rgb(30, 30, 40);
const RED: Color = Color::rgb(224, 91, 91);
const BLUE: Color = Color::rgb(79, 136, 222);
const BRIGHT_RED: Color = Color::rgb(255, 151, 151);

#[test]
fn current_sequences_are_independent_of_chunking() {
    let rows = [
        Row { name: "cr lf bs", input: b"abc\rZ\r\n12\x08X", lines: ["Zbc     ", "1X      "], cursor: (2, 1), attributes: &[] },
        Row { name: "tab", input: b"a\tb", lines: ["a      b", "        "], cursor: (7, 0), attributes: &[] },
        Row { name: "cup and movement", input: b"\x1b[2;4HX\x1b[A\x1b[2D!\x1b[B\x1b[C?", lines: ["  !     ", "   X?   "], cursor: (5, 1), attributes: &[] },
        Row { name: "cha vpa", input: b"\x1b[2d\x1b[3Gz", lines: ["        ", "  z     "], cursor: (3, 1), attributes: &[] },
        Row { name: "erase line", input: b"abcdef\x1b[3G\x1b[K", lines: ["ab      ", "        "], cursor: (2, 0), attributes: &[] },
        Row { name: "erase display", input: b"abc\r\nxyz\x1b[1;2H\x1b[J", lines: ["a       ", "        "], cursor: (1, 0), attributes: &[] },
        Row { name: "erase preceding", input: b"abc\r\nxyz\x1b[2;2H\x1b[1K\x1b[1J", lines: ["        ", "  z     "], cursor: (1, 1), attributes: &[] },
        Row { name: "erase all", input: b"abc\x1b[2J", lines: ["        ", "        "], cursor: (3, 0), attributes: &[] },
        Row { name: "sgr", input: b"\x1b[1;31;44mA\x1b[22;91;49mB\x1b[0mC", lines: ["ABC     ", "        "], cursor: (3, 0), attributes: &[(0, 0, RED, BLUE, true), (1, 0, BRIGHT_RED, BG, false)] },
        Row { name: "sgr 30", input: b"\x1b[30mX", lines: ["X       ", "        "], cursor: (1, 0), attributes: &[(0, 0, const { Color::rgb(0, 0, 0) }, BG, false)] },
        Row { name: "sgr 90", input: b"\x1b[90mX", lines: ["X       ", "        "], cursor: (1, 0), attributes: &[(0, 0, const { Color::rgb(60, 60, 60) }, BG, false)] },
        Row { name: "sgr 31", input: b"\x1b[31mX", lines: ["X       ", "        "], cursor: (1, 0), attributes: &[(0, 0, const { Color::rgb(224, 91, 91) }, BG, false)] },
        Row { name: "sgr 91", input: b"\x1b[91mX", lines: ["X       ", "        "], cursor: (1, 0), attributes: &[(0, 0, const { Color::rgb(255, 151, 151) }, BG, false)] },
        Row { name: "sgr 32", input: b"\x1b[32mX", lines: ["X       ", "        "], cursor: (1, 0), attributes: &[(0, 0, const { Color::rgb(70, 220, 70) }, BG, false)] },
        Row { name: "sgr 92", input: b"\x1b[92mX", lines: ["X       ", "        "], cursor: (1, 0), attributes: &[(0, 0, const { Color::rgb(130, 255, 130) }, BG, false)] },
        Row { name: "sgr 33", input: b"\x1b[33mX", lines: ["X       ", "        "], cursor: (1, 0), attributes: &[(0, 0, const { Color::rgb(255, 200, 60) }, BG, false)] },
        Row { name: "sgr 93", input: b"\x1b[93mX", lines: ["X       ", "        "], cursor: (1, 0), attributes: &[(0, 0, const { Color::rgb(255, 255, 120) }, BG, false)] },
        Row { name: "sgr 34", input: b"\x1b[34mX", lines: ["X       ", "        "], cursor: (1, 0), attributes: &[(0, 0, const { Color::rgb(79, 136, 222) }, BG, false)] },
        Row { name: "sgr 94", input: b"\x1b[94mX", lines: ["X       ", "        "], cursor: (1, 0), attributes: &[(0, 0, const { Color::rgb(139, 196, 255) }, BG, false)] },
        Row { name: "sgr 35", input: b"\x1b[35mX", lines: ["X       ", "        "], cursor: (1, 0), attributes: &[(0, 0, const { Color::rgb(220, 70, 220) }, BG, false)] },
        Row { name: "sgr 95", input: b"\x1b[95mX", lines: ["X       ", "        "], cursor: (1, 0), attributes: &[(0, 0, const { Color::rgb(255, 130, 255) }, BG, false)] },
        Row { name: "sgr 36", input: b"\x1b[36mX", lines: ["X       ", "        "], cursor: (1, 0), attributes: &[(0, 0, const { Color::rgb(70, 220, 220) }, BG, false)] },
        Row { name: "sgr 96", input: b"\x1b[96mX", lines: ["X       ", "        "], cursor: (1, 0), attributes: &[(0, 0, const { Color::rgb(130, 255, 255) }, BG, false)] },
        Row { name: "sgr 37", input: b"\x1b[37mX", lines: ["X       ", "        "], cursor: (1, 0), attributes: &[(0, 0, const { Color::rgb(180, 180, 180) }, BG, false)] },
        Row { name: "sgr 97", input: b"\x1b[97mX", lines: ["X       ", "        "], cursor: (1, 0), attributes: &[(0, 0, const { Color::rgb(240, 240, 240) }, BG, false)] },
    ];
    for row in rows {
        for mode in 0..3 {
            let mut vt = TermEmu::new(8, 2);
            let mut pos = 0;
            let mut seed = 0x1234u32;
            while pos < row.input.len() {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let n = match mode { 0 => row.input.len(), 1 => 1, _ => (seed as usize % 5) + 1 };
                let end = (pos + n).min(row.input.len());
                vt.feed(&row.input[pos..end]);
                pos = end;
            }
            assert_eq!(vt.cursor(), row.cursor, "{} mode {}", row.name, mode);
            for y in 0..2 {
                for (x, ch) in row.lines[y].chars().enumerate() {
                    let cell = vt.cell(x, y);
                    let attr = row.attributes.iter().find(|a| a.0 == x && a.1 == y)
                        .map(|a| (a.2, a.3, a.4)).unwrap_or((FG, BG, false));
                    assert_eq!((cell.ch, cell.fg, cell.bg, cell.bold), (ch, attr.0, attr.1, attr.2), "{} mode {} at {},{}", row.name, mode, x, y);
                }
            }
        }
    }
}

#[test]
fn characters_and_parser_bounds_are_independent_of_chunking() {
    let mut csi = b"\x1b[".to_vec();
    csi.extend(core::iter::repeat_n(b'0', 256));
    csi.extend_from_slice(b"m\x1b[31mX");
    let mut osc = b"\x1b]".to_vec();
    osc.extend(core::iter::repeat_n(b'x', 512));
    osc.extend_from_slice(b"\x07\x1b[31mX");
    let rows: Vec<(&str, Vec<u8>, &str, bool)> = vec![
        ("utf8_split", "Aé界B".as_bytes().to_vec(), "Aé界B", false),
        ("utf8_invalid", b"A\xe2\x82B\xffC".to_vec(), "A�B�C", false),
        ("combining", "a\u{301}界b".as_bytes().to_vec(), "á界b", false),
        ("16 parameters", b"\x1b[0;0;0;0;0;0;0;0;0;0;0;0;0;0;0;31mX".to_vec(), "X", true),
        ("excess parameters", b"\x1b[0;0;0;0;0;0;0;0;0;0;0;0;0;0;0;0;31mX".to_vec(), "X", false),
        ("long csi", csi, "X", true),
        ("long osc", osc, "X", true),
        ("can sub", b"\x1b[31\x18A\x1b]ignored\x1aB".to_vec(), "AB", false),
        ("unknown", b"\x1b[?31mA\x1b[1 qB\x1bZC".to_vec(), "ABC", false),
    ];
    for (name, input, expected, red) in rows {
        for mode in 0..3 {
            let mut vt = TermEmu::new(16, 2);
            let mut pos = 0;
            let mut seed = 0x1234u32;
            while pos < input.len() {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let n = match mode { 0 => input.len(), 1 => 1, _ => (seed as usize % 5) + 1 };
                let end = (pos + n).min(input.len());
                vt.feed(&input[pos..end]);
                pos = end;
            }
            let actual: String = (0..expected.chars().count()).map(|x| vt.cell(x, 0).ch).collect();
            assert_eq!(actual, expected, "{name} mode {mode}");
            assert_eq!(vt.cursor(), (expected.chars().count(), 0), "{name} mode {mode}");
            assert_eq!(vt.cell(0, 0).fg, if red { RED } else { FG }, "{name} mode {mode}");
        }
    }
    for mode in 0..3 {
        let mut vt = TermEmu::new(10002, 1);
        let input = b"\x1b[999999999G";
        for chunk in input.chunks(match mode { 0 => input.len(), 1 => 1, _ => 3 }) { vt.feed(chunk); }
        assert_eq!(vt.cursor(), (9998, 0), "clamp mode {mode}");
    }
}


struct ScreenRow {
    name: &'static str,
    input: &'static [u8],
    lines: &'static [&'static str],
    cursor: (usize, usize),
    alt: bool,
    visible: bool,
    attributes: &'static [(usize, usize, Color, Color, bool)],
}

fn screen(name: &'static str, input: &'static [u8], lines: &'static [&'static str], cursor: (usize, usize)) -> ScreenRow {
    ScreenRow { name, input, lines, cursor, alt: false, visible: true, attributes: &[] }
}

#[test]
fn screen_editing_and_modes_are_independent_of_chunking() {
    let rows = [
        ScreenRow { alt: true, ..screen("alt_screen_1049", b"MAIN\x1b[2;3H\x1b[?1049h", &["        ", "        "], (2, 1)) },
        screen("1049 restores main and cursor", b"MAIN\x1b[2;3H\x1b[?1049hALT\x1b[?1049l!", &["MAIN    ", "  !     "], (3, 1)),
        ScreenRow { alt: true, ..screen("1049 reentry clears", b"MAIN\x1b[?1049hALT\x1b[?1049l\x1b[?1049h", &["        ", "        "], (4, 0)) },
        screen("1049 repeated set preserves saved main", b"M\x1b[?1049hA\x1b[?1049h\x1b[?1049l!", &["M!      ", "        "], (2, 0)),
        screen("IND bottom margin", b"A\r\nB\r\nC\r\nD\x1b[2;3r\x1b[3;2H\x1bDX", &["A       ", "C       ", " X      ", "D       "], (2, 2)),
        screen("RI top margin", b"A\r\nB\r\nC\r\nD\x1b[2;3r\x1b[2;2H\x1bMX", &["A       ", " X      ", "B       ", "D       "], (2, 1)),
        screen("LF bottom margin", b"A\r\nB\r\nC\r\nD\x1b[2;3r\x1b[3;2H\nX", &["A       ", "C       ", " X      ", "D       "], (2, 2)),
        screen("index outside region", b"A\r\nB\r\nC\r\nD\x1b[2;3r\x1b[4;2H\x1bDX", &["A       ", "B       ", "C       ", "DX      "], (2, 3)),
        screen("region reset", b"A\r\nB\r\nC\r\nD\x1b[2;3r\x1b[r\x1b[4;1H\x1bD", &["B       ", "C       ", "D       ", "        "], (0, 3)),
        screen("invalid region ignored", b"\x1b[2;3H\x1b[3;2rX", &["        ", "  X     ", "        ", "        "], (3, 1)),
        screen("insert line in region", b"A\r\nB\r\nC\r\nD\x1b[2;3r\x1b[2;2H\x1b[L", &["A       ", "        ", "B       ", "D       "], (0, 1)),
        screen("delete lines clamped", b"A\r\nB\r\nC\r\nD\x1b[2;3r\x1b[2;2H\x1b[999M", &["A       ", "        ", "        ", "D       "], (0, 1)),
        screen("delete line moves remainder", b"A\r\nB\r\nC\r\nD\x1b[2;3r\x1b[2;2H\x1b[M", &["A       ", "C       ", "        ", "D       "], (0, 1)),
        screen("line edits outside region ignored", b"A\r\nB\r\nC\r\nD\x1b[2;3r\x1b[4;2H\x1b[L\x1b[M", &["A       ", "B       ", "C       ", "D       "], (1, 3)),
        screen("insert characters", b"abcdef\x1b[3G\x1b[2@", &["ab  cdef", "        "], (2, 0)),
        screen("delete characters", b"abcdef\x1b[3G\x1b[2P", &["abef    ", "        "], (2, 0)),
        screen("erase characters clamped", b"abcdef\x1b[3G\x1b[999X", &["ab      ", "        "], (2, 0)),
        ScreenRow { attributes: &[(0, 0, RED, BG, false), (2, 0, RED, BG, false)], ..screen("editing moves attributes", b"\x1b[31mAB\x1b[0mC\x1b[2G\x1b[@", &["A BC    ", "        "], (1, 0)) },
        screen("pending wrap", b"12345678", &["12345678", "        "], (7, 0)),
        screen("wrap on next character", b"12345678X", &["12345678", "X       "], (1, 1)),
        screen("CR cancels pending wrap", b"12345678\rX", &["X2345678", "        "], (1, 0)),
        screen("CUP cancels pending wrap", b"12345678\x1b[1;8HX", &["1234567X", "        "], (7, 0)),
        screen("SGR preserves pending wrap", b"12345678\x1b[0mX", &["12345678", "X       "], (1, 1)),
        screen("autowrap off and on", b"\x1b[?7l12345678XY\x1b[?7hZ!", &["1234567Z", "!       "], (1, 1)),
        screen("default tab stops", b"a\tb\tc", &["a       b      c", "                "], (15, 0)),
        screen("HTS TBC current and all", b"\x1b[3g\x1b[4G\x1bH\r\tA\x1b[4G\x1b[g\r\tB", &["   A   B", "        "], (7, 0)),
        screen("tab does not erase", b"abcdefgh\r\tX", &["abcdefgX", "        "], (7, 0)),
        ScreenRow { attributes: &[(0, 0, RED, BLUE, true), (1, 0, RED, BLUE, true), (2, 0, RED, BLUE, true)], ..screen("DECSC DECRC rendition", b"\x1b[1;31;44mAB\x1b7\x1b[0m\x1b[2;1Hq\x1b8Z", &["ABZ     ", "q       "], (3, 0)) },
        screen("DECSC restores pending wrap", b"12345678\x1b7\r\x1b8X", &["12345678", "X       "], (1, 1)),
        ScreenRow { visible: false, ..screen("DECTCEM hide", b"A\x1b[?25l", &["A       ", "        "], (1, 0)) },
        screen("DECTCEM show", b"A\x1b[?25l\x1b[?25h", &["A       ", "        "], (1, 0)),
        screen("private parameters stay private", b"A\x1b[?2J\x1b[25l", &["A       ", "        "], (1, 0)),
    ];
    for row in rows {
        for mode in 0..3 {
            let cols = row.lines[0].chars().count();
            let mut vt = TermEmu::new(cols, row.lines.len());
            let mut pos = 0;
            let mut seed = 0x1234u32;
            while pos < row.input.len() {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let n = match mode { 0 => row.input.len(), 1 => 1, _ => (seed as usize % 5) + 1 };
                let end = (pos + n).min(row.input.len());
                vt.feed(&row.input[pos..end]);
                pos = end;
            }
            assert_eq!(vt.alternate_screen(), row.alt, "{} mode {mode}", row.name);
            assert_eq!(vt.cursor_visible(), row.visible, "{} mode {mode}", row.name);
            assert_eq!(vt.cursor(), row.cursor, "{} mode {mode}", row.name);
            for (y, line) in row.lines.iter().enumerate() {
                assert_eq!(line.chars().count(), cols, "{} fixture width", row.name);
                for (x, ch) in line.chars().enumerate() {
                    let cell = vt.cell(x, y);
                    let attr = row.attributes.iter().find(|a| a.0 == x && a.1 == y)
                        .map(|a| (a.2, a.3, a.4)).unwrap_or((FG, BG, false));
                    assert_eq!((cell.ch, cell.fg, cell.bg, cell.bold), (ch, attr.0, attr.1, attr.2), "{} mode {mode} at {x},{y}", row.name);
                }
            }
        }
    }
}

#[test]
fn extended_color_is_independent_of_chunking() {
    let input = b"\x1b[38;5;196;48;5;25mA\x1b[38;2;1;2;3;48;2;4;5;6mB";
    for mode in 0..3 {
        let mut vt = TermEmu::new(8, 2);
        let mut pos = 0;
        let mut seed = 0x1234u32;
        while pos < input.len() {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let n = match mode { 0 => input.len(), 1 => 1, _ => (seed as usize % 5) + 1 };
            let end = (pos + n).min(input.len());
            vt.feed(&input[pos..end]);
            pos = end;
        }
        assert_eq!((vt.cell(0, 0).fg, vt.cell(0, 0).bg), (Color::rgb(255, 0, 0), Color::rgb(0, 95, 175)), "mode {mode}");
        assert_eq!((vt.cell(1, 0).fg, vt.cell(1, 0).bg), (Color::rgb(1, 2, 3), Color::rgb(4, 5, 6)), "mode {mode}");
    }
}

#[test]
fn rendition_replies_and_titles_are_independent_of_chunking() {
    let cases: &[(&[u8], &[(bool, bool)], &[u8], &str)] = &[
        (b"\x1b[4mA\x1b[24mB", &[(true, false), (false, false)], b"", "Terminal"),
        (b"\x1b[7mA\x1b[27mB", &[(false, true), (false, false)], b"", "Terminal"),
        (b"\x1b[1;4;7;38;2;1;2;3mA\x1b[0mB", &[(true, true), (false, false)], b"", "Terminal"),
        (b"\x1b[5n\x1b[2;4H\x1b[6n\x1b[c", &[], b"\x1b[0n\x1b[2;4R\x1b[?1;2c", "Terminal"),
        (b"\x1b]0;hello\x07", &[], b"", "hello"),
        (b"\x1b]2;world\x1b\\", &[], b"", "world"),
        (b"\x1b]0;old\x07\x1b]2;new\x07", &[], b"", "new"),
    ];
    for &(input, attrs, reply, title) in cases {
        for mode in 0..3 {
            let mut vt = TermEmu::new(8, 2);
            let mut pos = 0;
            let mut seed = 0x1234u32;
            while pos < input.len() {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let n = match mode { 0 => input.len(), 1 => 1, _ => (seed as usize % 5) + 1 };
                let end = (pos + n).min(input.len());
                vt.feed(&input[pos..end]);
                pos = end;
            }
            for (x, &(underline, inverse)) in attrs.iter().enumerate() {
                let cell = vt.cell(x, 0);
                assert_eq!((cell.underline, cell.inverse), (underline, inverse), "{input:?} mode {mode}");
            }
            assert_eq!(vt.replies.iter().copied().collect::<Vec<_>>(), reply, "{input:?} mode {mode}");
            assert_eq!(vt.title(), title, "{input:?} mode {mode}");
        }
    }
}

#[test]
fn decckm_tracks_application_cursor_mode() {
    let mut vt = TermEmu::new(8, 2);
    assert!(!vt.application_cursor_keys());
    vt.feed(b"\x1b[?1h");
    assert!(vt.application_cursor_keys());
    vt.feed(b"\x1b[?1l");
    assert!(!vt.application_cursor_keys());
}

#[test]
fn resize_keeps_surviving_text() {
    let mut vt = TermEmu::new(8, 3);
    vt.feed(b"first\x1b[2;1Hsecond");
    vt.resize(6, 2);
    assert_eq!((0..6).map(|x| vt.cell(x, 0).ch).collect::<String>(), "first ");
    assert_eq!((0..6).map(|x| vt.cell(x, 1).ch).collect::<String>(), "second");
    vt.resize(10, 4);
    assert_eq!((0..10).map(|x| vt.cell(x, 0).ch).collect::<String>(), "first     ");
    assert_eq!((0..10).map(|x| vt.cell(x, 1).ch).collect::<String>(), "second    ");
}

#[test]
fn bracketed_paste_mode_2004() {
    let mut vt = TermEmu::new(8, 2);
    assert!(!vt.bracketed_paste());
    vt.feed(b"\x1b[?2004h");
    assert!(vt.bracketed_paste());
    vt.feed(b"\x1b[?2004l");
    assert!(!vt.bracketed_paste());
}
#[test]
fn wide_cursor_and_window_queries() {
    let mut vt = libvt::TermEmu::new_wide(91, 28);
    vt.feed("界\x1b[6n\x1b[18t".as_bytes());
    assert_eq!(
        vt.replies.into_iter().collect::<Vec<_>>(),
        b"\x1b[1;3R\x1b[8;28;91t"
    );
}
#[test]
fn malformed_octets_each_occupy_one_cell() {
    let mut vt = TermEmu::new_wide(20, 2);
    vt.feed(b"\xe2\x82a\xfe");
    assert_eq!(vt.cursor(), (4, 0));
    assert_ne!(vt.cell(0, 0).ch, vt.cell(1, 0).ch);
    assert_eq!(vt.cell(0, 0).raw_byte(), Some(0xe2));
    assert_eq!(vt.cell(1, 0).raw_byte(), Some(0x82));
}
#[test]
fn ris_keeps_queued_replies() {
    let input = b"\x1b[5n\x1bc";
    for size in [1, 4, input.len()] {
        let mut vt = TermEmu::new_wide(12, 4);
        for chunk in input.chunks(size) { vt.feed(chunk); }
        assert_eq!(vt.replies.into_iter().collect::<Vec<_>>(), b"\x1b[0n", "chunk size {size}");
    }
}
#[test]
fn ris_recovers_from_an_interrupted_sequence() {
    let long_csi = [b"\x1b[".as_slice(), &[b'0'; 256]].concat();
    for partial in [b"\x1b[31".as_slice(), &long_csi, b"\x1b]2;title", b"\x1b]2;title\x1b"] {
        let input = [b"\x1b[?25lX", partial, b"\x1bc"].concat();
        for size in [1, input.len()] {
            let mut vt = TermEmu::new_wide(12, 4);
            for chunk in input.chunks(size) { vt.feed(chunk); }
            assert!(vt.cursor_visible(), "{partial:?} chunk size {size}");
            assert_eq!((vt.cursor(), vt.cell(0, 0).ch), ((0, 0), ' '), "{partial:?} chunk size {size}");
            vt.feed(b"ok");
            assert_eq!((vt.cell(0, 0).ch, vt.cell(1, 0).ch), ('o', 'k'), "{partial:?} chunk size {size}");
        }
    }
}

/// WCAG 2 relative luminance of an sRGB color.
fn luminance(c: Color) -> f64 {
    let linear = |v: u8| {
        let v = f64::from(v) / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
}

/// The palette's rule: SGR 31 to 37 (7 of 8 base colors; black is
/// exempt) read at 4.5:1 or more on the default background, the WCAG 2 AA ratio for normal text.
#[test]
fn base_colors_other_than_black_reach_4_5_to_1_on_the_background() {
    let back = luminance(libvt::BG_COLOR) + 0.05;
    for code in 31..=37u8 {
        let mut vt = TermEmu::new(2, 1);
        vt.feed(&[b"\x1b[".as_slice(), code.to_string().as_bytes(), b"mX"].concat());
        let fg = vt.cell(0, 0).fg;
        let ratio = (luminance(fg) + 0.05) / back;
        assert!(ratio >= 4.5, "SGR {code} {fg:?} is {ratio:.2}:1 on {:?}", libvt::BG_COLOR);
    }
}

fn row(vt: &TermEmu, y: usize) -> String {
    (0..vt.size().0).map(|x| vt.cell(x, y).ch).collect()
}

/// `feed` puts a run of ASCII on the screen at once. It has to do what the bytes do one by one.
#[test]
fn random_output_is_independent_of_chunking() {
    let pieces: [&[u8]; 26] = [
        b"plain text ", b"a line longer than the screen is wide", b"\n", b"\r", b"\t", b"\x08", b"\x1b[31m", b"\x1b[m",
        b"\x1b[?7l", b"\x1b[?7h", b"\x1b[2;4r", b"\x1b[r", b"\x1b[3;9H", b"\x1b[2J", b"\x1b[K", b"\x1b[2L", b"\x1bM", b"\x1bD",
        b"\x1b7", b"\x1b8", b"\x1b[?1049h", b"\x1b[?1049l", "\u{754c}\u{e9}".as_bytes(), b"\xe7\x95", b"\xff", b"\x1b]0;t\x07",
    ];
    let mut seed = 0x725u32;
    let mut next = |n: usize| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 16) as usize % n
    };
    for round in 0..300 {
        let input: Vec<u8> = (0..60).flat_map(|_| pieces[next(pieces.len())]).copied().collect();
        let mut whole = TermEmu::new_wide(12, 5);
        let mut bytes = TermEmu::new_wide(12, 5);
        whole.feed(&input);
        for byte in &input { bytes.feed(&[*byte]); }
        assert_eq!(whole.cursor(), bytes.cursor(), "round {round}");
        assert_eq!(whole.scrollback.lines.len(), bytes.scrollback.lines.len(), "round {round}");
        for (x, y) in (0..5).flat_map(|y| (0..12).map(move |x| (x, y))) {
            let [a, b] = [&whole, &bytes].map(|vt| { let c = vt.cell(x, y); (c.ch, c.raw_byte(), c.fg, c.bg) });
            assert_eq!(a, b, "round {round} at {x},{y}");
        }
    }
}

#[test]
fn a_wide_character_stays_in_one_row() {
    let mut vt = TermEmu::new_wide(4, 2);
    vt.feed("abc\u{754c}".as_bytes());
    assert_eq!((row(&vt, 0), row(&vt, 1), vt.cursor()), ("abc ".into(), "\u{754c}   ".into(), (2, 1)));
    let mut vt = TermEmu::new_wide(4, 2);
    vt.feed("\x1b[?7labcd\u{754c}".as_bytes());
    assert_eq!((row(&vt, 0), row(&vt, 1), vt.cursor()), ("ab\u{754c} ".into(), "    ".into(), (3, 0)));
    let mut vt = TermEmu::new_wide(1, 2);
    vt.feed("\u{754c}\u{754c}".as_bytes());
    assert_eq!((row(&vt, 0), row(&vt, 1), vt.cursor()), ("\u{754c}".into(), "\u{754c}".into(), (0, 1)));
}

#[test]
fn each_broken_or_wrong_byte_is_shown_once() {
    // Long forms, a surrogate, and what is past U+10FFFF end at the second byte.
    for (input, expected) in [
        (b"\xc0\x80.".as_slice(), "\u{fffd}\u{fffd}. "),
        (b"\xe0\x80.", "\u{fffd}\u{fffd}. "),
        (b"\xed\xa0.", "\u{fffd}\u{fffd}. "),
        (b"\xf4\x90.", "\u{fffd}\u{fffd}. "),
        (b"\xf0\x9f\xe2\x82\xac.", "\u{fffd}\u{20ac}. "),
        (b"\xf4\x8f\xbf\xbf.", "\u{10ffff}.  "),
    ] {
        let mut vt = TermEmu::new(4, 1);
        vt.feed(input);
        assert_eq!(row(&vt, 0), expected, "{input:?}");
    }
}

#[test]
fn whole_screen_erasures_count_and_others_do_not() {
    let mut vt = TermEmu::new(4, 2);
    for (input, counts) in [
        (b"\x1b[2J".as_slice(), true),
        (b"\x1b[3J", false),
        (b"\x1b[J", true),
        (b"\x1b[1;2H\x1b[J", false),
        (b"\x1b[1J", false),
        (b"\x1b[2;4H\x1b[1J", true),
        (b"\x1b[2K", false),
    ] {
        let before = vt.screen_generation();
        vt.feed(input);
        assert_eq!(vt.screen_generation() != before, counts, "{input:?}");
    }
}

#[test]
fn resizing_keeps_both_screens_and_the_tab_stops() {
    let mut vt = TermEmu::new(12, 3);
    vt.feed(b"main text\x1b[2;12H\x1bH\x1b7\x1b[?1049h\x1b[2;1Hother\x1b[2;3r");
    vt.resize(6, 2);
    assert_eq!(row(&vt, 0), "      ");
    vt.resize(20, 4);
    vt.feed(b"\x1b[4;1H\n");
    assert_eq!(row(&vt, 0), "other ".to_owned() + &" ".repeat(14), "the margins are the whole screen");
    vt.feed(b"\x1b[?1049l");
    assert_eq!(row(&vt, 0), "main text".to_owned() + &" ".repeat(11));
    vt.feed(b"\r");
    let stops: Vec<usize> = (0..5).map(|_| { vt.feed(b"\t"); vt.cursor().0 }).collect();
    assert_eq!(stops, [8, 11, 16, 19, 19]);
}

#[test]
fn a_saved_cursor_outlasts_other_sizes() {
    for screen in ["", "\x1b[?1049h"] {
        let mut vt = TermEmu::new(80, 2);
        vt.feed(b"\x1b[2;71H\x1b7\x1b[H");
        vt.feed(screen.as_bytes());
        vt.resize(40, 1);
        vt.resize(80, 2);
        vt.feed(if screen.is_empty() { b"" } else { b"\x1b[?1049l" });
        vt.feed(b"\x1b8");
        assert_eq!(vt.cursor(), (70, 1), "{screen:?}");
    }
    // While the screen is too small, it is as near as it can be.
    let mut vt = TermEmu::new(80, 2);
    vt.feed(b"\x1b[2;71H\x1b7\x1b[H");
    vt.resize(40, 1);
    vt.feed(b"\x1b8");
    assert_eq!(vt.cursor(), (39, 0));
    // The wrap that was pending with it is too, when only the height changed.
    let mut vt = TermEmu::new(8, 2);
    vt.feed(b"12345678\x1b7");
    vt.resize(8, 3);
    vt.feed(b"\x1b8X");
    assert_eq!((row(&vt, 0).as_str(), row(&vt, 1).as_str()), ("12345678", "X       "));
}

#[test]
fn sizes_are_answered_only_when_asked_alone() {
    let mut vt = TermEmu::new(8, 2);
    vt.feed(b"\x1b[14t\x1b[14;2t\x1b[18t\x1b[21t\x1b[1c\x1b[?6n");
    assert_eq!(vt.replies.iter().copied().collect::<Vec<_>>(), b"\x1b[4;0;0t\x1b[8;2;8t");
}

#[test]
fn colors_that_are_no_colors_change_nothing() {
    for (input, bold) in [
        (b"\x1b[38:5;1mX".as_slice(), true),
        (b"\x1b[38;5;256;1mX", true),
        (b"\x1b[38;2;1;2;256;1mX", true),
        (b"\x1b[38;5mX", false),
        (b"\x1b[48;2;1;1mX", false),
        (b"\x1b[38;1mX", false),
        (b"\x1b[1;48;3;22;22;22mX", true),
        (b"\x1b[31;1;999;39mX", true),
    ] {
        let mut vt = TermEmu::new(8, 1);
        vt.feed(input);
        let cell = vt.cell(0, 0);
        assert_eq!((cell.ch, cell.fg, cell.bg, cell.bold), ('X', FG, BG, bold), "{input:?}");
    }
}

fn show(input: &str, cols: usize, rows: usize) -> TermEmu {
    let mut whole = TermEmu::new_wide(cols, rows);
    whole.feed(input.as_bytes());
    let mut bytes = TermEmu::new_wide(cols, rows);
    for byte in input.bytes() { bytes.feed(&[byte]); }
    for y in 0..rows { assert_eq!(row(&whole, y), row(&bytes, y), "{input:?} by the byte"); }
    assert_eq!((whole.cursor(), &whole.replies), (bytes.cursor(), &bytes.replies), "{input:?} by the byte");
    whole
}

/// Each sequence does its work or nothing, and none of its bytes is text.
#[test]
fn sequences_leave_no_stray_text() {
    for (input, expected) in [
        // Character sets: a VT100 draws lines with G1 behind SO, or with G0 designated anew.
        ("\x1b(Ba\x1b)0\x0elqk\x0fb", "a┌─┐b"),
        ("\x1b(0lqk\x1b(Bq", "┌─┐q"),
        ("\x1b(0q\x1b7\x1b(Bq\x1b8q", "──"),
        ("\x1b%Ga\x1b#3b\x1b F.", "ab."),
        // Strings end at ST, and in a string BEL ends only an OSC.
        ("a\x1bP1$r0m\x1b\\b\x1b_x\x07y\x1b\\c\x1b^z\x1b\\d", "abcd"),
        ("a\x1b]8;;http://example.com/\x1b\\b\x1b]8;;\x07c", "abc"),
        // An ESC that begins no ST ends the string and begins a sequence.
        ("\x1b]2;title\x1b[2Ca", "  a"),
        // A control inside a sequence is executed at once.
        ("ab\x1b[\x08Dc", "cb"),
        ("\x1b[1;31\x1b[Ca", " a"),
        ("\x1b[4:3;58:2::1:2:3ma\x1b[>4;2m\x1b[?4m\x1b[<u\x1b[=1;1ub\x1b[2 qc\x1b[!pd", "abcd"),
        ("ab\x1b[3bc", "abbbbc"),
        ("abc\r\x1b[4hx\x1b[4ly", "xybc"),
        ("a\u{85}b", "ab"),
    ] {
        assert_eq!(row(&show(input, 12, 2), 0).trim_end(), expected, "{input:?}");
    }
}

#[test]
fn letters_with_marks_keep_their_place() {
    for (input, expected, column) in [
        ("Mu\u{308}ller \u{141}o\u{301}dz\u{301}", "Müller Łódź", 11),
        ("e\u{323}\u{302}.", "\u{1ec7}.", 2),
        ("\u{1112}\u{1161}\u{11ab}.", "한 .", 3),
        ("x\u{301}.", "x.", 2),
        ("\u{301}.", ".", 1),
        // The mark of the last letter of a row stays with it.
        ("123456789ABe\u{301}F", "123456789ABé", 1),
    ] {
        let vt = show(input, 12, 2);
        assert_eq!((row(&vt, 0).trim_end(), vt.cursor().0), (expected, column), "{input:?}");
    }
    // Without autowrap too, unless the cursor was put there after it.
    assert_eq!(row(&show("\x1b[?7lAe\u{301}", 2, 1), 0), "Aé");
    assert_eq!(row(&show("\x1b[?7lAxe\u{301}", 2, 1), 0), "Aé");
    assert_eq!(row(&show("\x1b[?7lAe\x1b[2G\u{301}", 2, 1), 0), "Áe");
    // Half of a wide letter is no letter.
    assert_eq!(row(&show("a界\x1b[3Gx", 5, 1), 0), "a x  ");
    assert_eq!(row(&show("a界b\x1b[2Gx", 5, 1), 0), "ax b ");
    // At the right edge too, after an insertion.
    assert_eq!(row(&show("ab界\r\x1b[@", 4, 1), 0), " ab ");
    assert_eq!(row(&show("ab界\r\x1b[2@", 4, 1), 0), "  ab");
    assert_eq!(row(&show("ab界\r\x1b[4hx", 4, 1), 0), "xab ");
    assert_eq!(row(&show("a界b\r\x1b[@", 4, 1), 0), " a界 ");
    // In a narrower window it goes to the next row.
    let mut vt = show("ab界", 4, 1);
    vt.resize(3, 1);
    assert_eq!((row(&vt, 0).trim_end(), vt.scrollback.lines.len()), ("界", 1));
}

#[test]
fn hidden_text_has_nothing_that_shows_it() {
    let vt = show("\x1b[1;8;44ma\x1b[28mb", 4, 1);
    let (hidden, shown) = (vt.cell(0, 0), vt.cell(1, 0));
    assert_eq!((hidden.fg, hidden.bg, hidden.bold), (BLUE, BLUE, false));
    assert_eq!((shown.fg, shown.bg, shown.bold), (FG, BLUE, true));
}

#[test]
fn erasing_keeps_the_background_of_the_pen() {
    for input in ["\x1b[7;44mab\x1b[K", "\x1b[44mab\x1b[J", "\x1b[44m\x1b[2J", "\x1b[44mab\x1b[1;1H\x1b[9P", "\x1b[44m\x1b[L", "\x1b[44m\x1b[9X"] {
        let vt = show(input, 8, 1);
        let cell = vt.cell(5, 0);
        assert_eq!((cell.ch, cell.bg, cell.inverse, cell.underline), (' ', BLUE, false, false), "{input:?}");
    }
    // A match that ends in the last column, as grep marks it.
    let vt = show("\x1b[31mabcd\x1b[K\x1b[m\x1b[Ke", 4, 2);
    assert_eq!((row(&vt, 0), row(&vt, 1)), ("abcd".into(), "e   ".into()));
}

#[test]
fn erasing_the_history_leaves_the_screen() {
    let mut vt = show("one\r\ntwo\r\nthree", 8, 2);
    assert_eq!(vt.scrollback.lines.len(), 1);
    vt.feed(b"\x1b[3J");
    assert_eq!((vt.scrollback.lines.len(), row(&vt, 0), row(&vt, 1), vt.cursor()), (0, "two     ".into(), "three   ".into(), (5, 1)));
}

#[test]
fn questions_get_answers() {
    for (input, reply) in [
        ("\x1b[c\x1bZ\x1b[0c", "\x1b[?1;2c\x1b[?1;2c\x1b[?1;2c"),
        ("\x1b[>c\x1b[>0c", "\x1b[>41;300;0c\x1b[>41;300;0c"),
        ("\x1b[>q", "\x1bP>|libvt\x1b\\"),
        ("\x1b[?2004$p\x1b[?2004h\x1b[?2004$p\x1b[?2026$p", "\x1b[?2004;2$y\x1b[?2004;1$y\x1b[?2026;0$y"),
        ("\x1b]10;?\x07\x1b]11;?\x1b\\", "\x1b]10;rgb:cccc/cccc/cccc\x07\x1b]11;rgb:1e1e/1e1e/2828\x1b\\"),
        ("\x1bP+q544e\x1b\\", "\x1bP0+r\x1b\\"),
        ("\x1bP$q q\x1b\\\x1b[5 q\x1bP$q q\x1b\\", "\x1bP1$r4 q\x1b\\\x1bP1$r5 q\x1b\\"),
        ("\x1b[2r\x1bP$qr\x1b\\\x1bP$qm\x1b\\", "\x1bP1$r1;2r\x1b\\\x1bP0$r\x1b\\"),
        ("\x1b[=c\x1b[>7u\x1b]52;c;?\x07", ""),
    ] {
        let replies: Vec<u8> = show(input, 8, 2).replies.into_iter().collect();
        assert_eq!(String::from_utf8(replies).unwrap(), reply, "{input:?}");
        // A program that echoes what it reads sends the answers back, and that has to end.
        assert!(show(reply, 8, 2).replies.is_empty(), "the answers to {input:?} ask something");
    }
}

#[test]
fn a_title_comes_back_from_the_stack() {
    let vt = show("\x1b]2;shell\x07\x1b[22;0;0t\x1b]2;editor\x07\x1b[23;0;0t", 8, 2);
    assert_eq!(vt.title(), "shell");
}
