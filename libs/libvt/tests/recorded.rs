//! What programs of every day write to a terminal, and the screen that has to come of it.
//!
//! Each file in `data/recorded` is one program on a screen of 80 by 24, recorded from the outside:
//! ours, and Debian 13's, with `TERM=bterm` or, where the name begins with xterm, `xterm-256color`.
//! A step is a line `> KEYS`, lines `< BYTES` that the program wrote, a line `= X Y` with the cursor
//! after them, and a line `ROW TEXT` for each row that changed. The screens are those that tmux
//! 3.5a showed when it got the same bytes, so they do not come from libvt.
use libvt::{Color, TermEmu};

const COLS: usize = 80;
const ROWS: usize = 24;

fn bytes(text: &str) -> Vec<u8> {
    let (mut out, mut rest) = (Vec::new(), text.bytes());
    while let Some(byte) = rest.next() {
        out.push(if byte != b'\\' { byte } else {
            match rest.next().unwrap() {
                b'e' => 0x1b,
                b'x' => {
                    let digits = [rest.next().unwrap(), rest.next().unwrap()];
                    u8::from_str_radix(core::str::from_utf8(&digits).unwrap(), 16).unwrap()
                }
                other => other,
            }
        });
    }
    out
}

type Look = (char, Vec<char>, Color, Color, [bool; 5]);

/// What one can see of a row: of a space, only the background and the lines.
fn look(vt: &TermEmu, y: usize) -> Vec<Look> {
    (0..COLS).map(|x| {
        let c = vt.cell(x, y);
        let (fg, bg) = if c.inverse { (c.bg, c.fg) } else { (c.fg, c.bg) };
        let marks = vt.marks(c).to_vec();
        if c.ch == ' ' && !c.underline && !c.struck() { return (' ', marks, bg, bg, [false; 5]); }
        (c.ch, marks, fg, bg, [c.bold, c.underline, c.italic(), c.struck(), c.blinks()])
    }).collect()
}

#[test]
fn programs_get_the_screen_they_meant() {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/recorded");
    let mut files = 0;
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        files += 1;
        let mut vt = TermEmu::new_wide(COLS, ROWS);
        let mut rows = vec![Vec::new(); ROWS];
        for step in text.strip_prefix("> ").unwrap().split("\n> ") {
            let (keys, rest) = step.split_once('\n').unwrap();
            let mut written: Vec<Vec<u8>> = Vec::new();
            let mut cursor = "";
            for line in rest.lines() {
                let (kind, line) = line.split_once(' ').unwrap();
                match kind {
                    "<" => written.push(bytes(line)),
                    "=" => cursor = line,
                    row => rows[row.parse::<usize>().unwrap()] = bytes(line),
                }
            }
            vt.feed(&written.join(&b'\n'));
            for (y, row) in rows.iter().enumerate() {
                let mut line = TermEmu::new_wide(COLS, 1);
                line.feed(b"\x1b[?7l");
                line.feed(row);
                assert_eq!(look(&vt, y), look(&line, 0), "{name} after {keys:?}, row {y}");
            }
            let (x, y) = vt.cursor();
            // tmux counts one column more when the row is full.
            let cursor = cursor.replace("80 ", "79 ");
            assert_eq!(format!("{x} {y}"), cursor, "{name} after {keys:?}, the cursor");
        }
    }
    assert!(files > 0);
}
