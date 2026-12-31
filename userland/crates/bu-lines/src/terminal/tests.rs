use super::{dump, Terminal};
use crate::Editor;

struct Random(u64);
impl Random {
    fn next(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % below.max(1) as u64) as usize
    }
}

/// What programs write, with parts of it lost or doubled.
fn noise(random: &mut Random, count: usize) -> Vec<u8> {
    let parts: [&[u8]; 20] = [
        b"\x1b]51;[\"call\", \"Tapi_x\", 1]\x07",
        b"\x1b]51;[\"drop\"",
        b"\x1b]51;",
        b"\x1b]2;name\x07",
        b"\x1b[31;1m",
        b"\x1b[38;2;1;2;3m",
        b"\x1b[2J\x1b[H",
        b"\x1b[999;999H",
        b"\x1b[?1049h",
        b"\x1b[?1049l",
        b"\x1b[5L\x1b[3M",
        b"\r\n\n\n",
        b"\x00",
        b"\xe6\xbc\xa2",
        b"e\xcc\x81",
        b"\xff\xfe",
        b"text and more of it",
        b"\x1b[K",
        b"\t",
        b"\x1b[6n",
    ];
    let mut all = Vec::new();
    for _ in 0..count {
        let part = parts[random.next(parts.len())];
        all.extend(&part[..part.len() - random.next(3).min(part.len())]);
        if random.next(4) == 0 {
            all.push(random.next(256) as u8);
        }
    }
    all
}

#[test]
fn whatever_a_program_writes_stays_in_its_terminal() {
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    for _ in 0..300 {
        let mut terminal = Terminal::new(None, (1 + random.next(12), 1 + random.next(30)));
        for _ in 0..20 {
            let count = random.next(12);
            let data = noise(&mut random, count);
            let whole = random.next(data.len() + 1);
            terminal.feed(&data[..whole]);
            terminal.feed(&data[whole..]);
            if random.next(5) == 0 {
                terminal.resize((1 + random.next(12), 1 + random.next(30)));
            }
            terminal.left();
            assert!(terminal.screen().len() <= terminal.size().0.max(1));
        }
    }
}

#[test]
fn a_message_can_come_in_parts_and_is_not_shown() {
    let data = b"a\x1b]51;[\"call\"]\x07b\x1b]51;[2]\x1b\\c";
    for at in 0..data.len() {
        let mut terminal = Terminal::new(None, (2, 10));
        let mut messages = terminal.feed(&data[..at]);
        messages.extend(terminal.feed(&data[at..]));
        assert_eq!(messages, [&b"[\"call\"]"[..], b"[2]"]);
        assert_eq!(&terminal.screen()[0].text[..], b"abc", "{at}");
    }
}

#[test]
fn a_picture_of_a_screen_reads_back_as_it_was_and_a_damaged_one_ends() {
    let mut random = Random(0x1234_5678_9abc_def1);
    for _ in 0..200 {
        let mut terminal = Terminal::new(None, (4, 20));
        let data = noise(&mut random, 12);
        terminal.feed(&data);
        let mut picture = dump::drawn(&terminal, [0, 0xff_ffff], (usize::MAX, usize::MAX));
        let read = dump::read(&picture);
        assert_eq!(read.rows.len(), 4);
        // What it draws again is the same picture.
        for (row, y) in read.rows.iter().zip(0..) {
            let text: String = row.iter().map(|glyph| glyph.ch).collect();
            let glyphs = bu_mux::history::glyphs(&terminal.vt, terminal.vt.row(y));
            let own: String = glyphs
                .iter()
                .filter(|g| g.width > 0)
                .map(|g| g.ch)
                .collect();
            assert_eq!(text, own);
        }
        for _ in 0..10 {
            let at = random.next(picture.len());
            match random.next(3) {
                0 => picture[at] = random.next(256) as u8,
                1 => drop(picture.drain(at..(at + 5).min(picture.len()))),
                _ => drop(picture.splice(at..at, *b"@9999|")),
            }
            if picture.is_empty() {
                break;
            }
            let damaged = dump::read(&picture);
            assert!(damaged.rows.iter().map(Vec::len).sum::<usize>() <= dump::MOST_CELLS);
            dump::difference(&read, &damaged, 20);
        }
    }
    let many = dump::read(&b"|a@999999999999999\n".repeat(100));
    assert!(many.rows.iter().all(|row| row.len() == dump::WIDEST));
    let many = dump::read(&b"|a\n".repeat(dump::MOST_CELLS));
    let wide = dump::read(b"|a@999999999999999");
    let differs = dump::difference(&many, &wide, dump::WIDEST);
    assert!(differs.len() * dump::WIDEST <= dump::MOST_CELLS);
}

#[test]
fn only_so_many_lines_that_left_the_screen_stay() {
    let mut editor = Editor::default();
    let file = editor.number;
    editor
        .set_value(b"termwinscroll", &crate::value::Value::Number(50))
        .unwrap();
    let mut terminal = Terminal::new(None, (5, 20));
    terminal.phase = super::Phase::Runs;
    editor.terminals.insert(file, Box::new(terminal));
    let mut out = Vec::new();
    for n in 0..1000 {
        editor.feed_terminal(file, format!("line {n}\r\n").as_bytes(), &mut out);
        assert!(editor.buffer.rows() <= 51);
    }
    editor.rest_terminal();
    let last = editor.buffer.rows();
    assert_eq!(&editor.buffer.line(last).unwrap()[..], b"line 999");
    assert_eq!(editor.buffer.dot, last);
    let looks = editor.terminals[&file].looks.len();
    assert_eq!(looks, last);
    assert!(editor.resume_terminal());
}
