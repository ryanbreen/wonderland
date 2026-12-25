//! Keys to the editor, where the result is our own or a terminal cannot show it.
use bu_prompt::{
    complete::{Kind, Matches},
    editor::{Editor, Host, Step},
    history::{Entry, History},
    screen::{Screen, Shape},
    settings::Settings,
};

struct Nobody;

impl Host for Nobody {
    fn matches(&mut self, _: &[u8], _: usize, _: Kind, _: &Settings) -> Option<Matches> {
        None
    }
}

fn history(lines: &[&str]) -> History {
    let mut history = History::default();
    for line in lines {
        history.push(Entry::new(line.as_bytes(), None));
    }
    history
}

/// Type each character by itself, and say whether a line was accepted.
fn keys(editor: &mut Editor, history: &mut History, text: &str) -> bool {
    text.bytes().any(|byte| {
        editor.push(byte);
        editor.step(history, &mut Nobody) == Step::Accept
    })
}

fn editor(vi: bool, history: &mut History) -> Editor {
    let mut editor = Editor::default();
    editor.set_vi(vi);
    editor.start(b"", history);
    editor
}

const PASTE: &str = "\x1b[200~its a test\ntouch x\n\x1b[201~";

#[test]
fn no_part_of_a_paste_is_a_key() {
    let starts = [
        (false, ""),
        (false, "\x16"),
        (false, "\x18"),
        (false, "\x1d"),
        (false, "\x1b5"),
        (false, "\x12"),
        (false, "\x12\x16"),
        (false, "\x1bp"),
        (true, ""),
        (true, "ab\x1b"),
        (true, "ab\x1bd"),
        (true, "ab\x1bf"),
        (true, "ab\x1br"),
        (true, "ab\x1b\""),
        (true, "ab\x1b/"),
    ];
    for (vi, start) in starts {
        let mut past = history(&["one"]);
        let mut editor = editor(vi, &mut past);
        assert!(!keys(&mut editor, &mut past, start), "{start:?}");
        assert!(!keys(&mut editor, &mut past, PASTE), "{start:?}");
        assert!(!editor.is_pasting(), "{start:?}");
    }
}

#[test]
fn a_paste_that_a_signal_ends_is_forgotten() {
    let mut past = history(&[]);
    let mut editor = editor(false, &mut past);
    keys(&mut editor, &mut past, "\x1b[200~echo a");
    assert!(editor.is_pasting());
    editor.drop_paste();
    assert!(!editor.is_pasting());
    assert_eq!(editor.line, b"");
}

#[test]
fn a_yank_pop_needs_the_text_of_the_last_yank() {
    let mut past = history(&[]);
    let mut editor = editor(false, &mut past);
    keys(&mut editor, &mut past, "ab\x15cd\x15\x19\x15");
    keys(&mut editor, &mut past, "\x1by\x1by");
    editor.start(b"", &mut past);
    keys(&mut editor, &mut past, "\x1byx");
    assert_eq!(editor.line, b"x");
}

#[test]
fn the_editor_follows_a_history_that_the_shell_changes() {
    let mut past = history(&["one", "two", "three"]);
    past.set_limit(Some(3));
    let mut editor = editor(false, &mut past);
    // Change the last line and the one before it, and go back to the last.
    keys(&mut editor, &mut past, "\x10a\x10b\x0e");
    assert_eq!(editor.line, b"threea");
    past.push(Entry::new(b"four", None));
    keys(&mut editor, &mut past, "\x10");
    assert_eq!(editor.line, b"twob");
    keys(&mut editor, &mut past, "\x1f\x0e\x0e");
    assert_eq!(editor.line, b"four");
    past.clear();
    assert!(!keys(&mut editor, &mut past, "\x10\x1f\x1f\x0e\x1b."));
}

#[test]
fn a_very_large_count_ends() {
    let mut past = history(&[]);
    let mut editor = editor(false, &mut past);
    keys(
        &mut editor,
        &mut past,
        "a b\x1b999999999\x1bf\x1b1000000\x1bb",
    );
    assert_eq!(editor.point, 0);
}

/// A terminal puts a wide character that does not fit in the next row.
#[test]
fn the_cursor_goes_with_a_wide_character_to_the_next_row() {
    let mut screen = Screen::default();
    screen.begin(Shape {
        columns: 8,
        ..Shape::default()
    });
    let place = |cursor| screen.locate(b"$ ", "abcde日x".as_bytes(), cursor);
    assert_eq!([4, 5, 8].map(place), [(0, 6), (1, 0), (1, 2)]);
}
