//! The question about a file that another editor has open, or that one did not save before it
//! ended: Vim's reference manual, recover.txt, ATTENTION.
use crate::display::one_row;
use bu_lines::{Answer, Opener};
use bu_screen::Key;

const KEYS: &str = "[O]pen Read-Only, (E)dit anyway, (R)ecover, (Q)uit, (A)bort: ";
const MORE_KEYS: &str =
    "[O]pen Read-Only, (E)dit anyway, (R)ecover, (D)elete it, (Q)uit, (A)bort: ";

/// The lines of the question before the keys that answer it.
pub(crate) fn text(name: &[u8], opener: &Opener) -> Vec<Vec<u8>> {
    let name = [b"         file: ", name].concat();
    let yes = |yes: bool| if yes { "YES" } else { "no" };
    let running = match opener.running {
        true => " (STILL RUNNING)",
        false => "",
    };
    let process = format!("   process ID: {}{running}", opener.process);
    let mut text: Vec<Vec<u8>> = vec![b"E325: ATTENTION".into()];
    let advice: &[&str] = match opener.running {
        true => {
            text.push(b"Another editor has this file open:".into());
            &[
                "If you edit it here too, the one that saves last undoes what the other did.",
                "Quit, or open it only to read it.",
            ]
        }
        false => {
            text.push(b"An editor ended without saving its edits of this file:".into());
            &[
                "Recover them, look at the text, and save it. The copy of the edits stays",
                "until you delete it, here or the next time that you open the file.",
            ]
        }
    };
    text.push(name);
    text.push(process.into());
    text.push(format!("     modified: {}", yes(opener.modified)).into());
    text.push(Vec::new());
    text.extend(advice.iter().map(|line| line.as_bytes().to_vec()));
    text.push(Vec::new());
    text
}

/// The names of the keys that answer it.
pub(crate) fn keys(opener: &Opener) -> &'static str {
    if opener.running {
        KEYS
    } else {
        MORE_KEYS
    }
}

/// The question as it takes the whole screen, and where the cursor is.
pub(crate) fn question(
    name: &[u8],
    opener: &Opener,
    rows: usize,
    cols: usize,
) -> (Vec<Vec<u8>>, usize, usize) {
    let mut text = text(name, opener);
    let keys = keys(opener);
    let mut start = 0;
    while start < keys.len() {
        text.push(one_row(keys.as_bytes(), start, cols));
        start += cols;
    }
    let col = (keys.len() % cols).min(cols - 1) + 1;
    let mut screen: Vec<_> = text.iter().map(|line| one_row(line, 0, cols)).collect();
    // The keys count more than what is before them.
    screen.drain(..screen.len().saturating_sub(rows));
    let row = screen.len();
    screen.resize(rows, Vec::new());
    (screen, row, col)
}

/// What a key says about the file. Measured: a key that is not one of the answers does
/// nothing, and Escape is to edit it.
pub(crate) fn answer(key: &Key, opener: &Opener) -> Option<Answer> {
    let byte = match key {
        Key::Escape => b'e',
        Key::Enter => b'o',
        Key::Byte(3) => b'q',
        Key::Byte(byte) => byte.to_ascii_lowercase(),
        _ => 0,
    };
    Some(match byte {
        b'e' => Answer::Edit,
        b'o' => Answer::OnlyRead,
        b'r' => Answer::Recover,
        b'd' if !opener.running => Answer::Delete,
        b'q' => Answer::Quit,
        b'a' => Answer::Abort,
        _ => return None,
    })
}
