//! Ctrl-K: two characters that stand for another one. Vim's reference manual, digraph.txt.
use crate::{edit::Visual, typing::encode};
use bu_lines::Editor;
use bu_screen::Key;

/// What has come after Ctrl-K: the first of the two characters, or nothing yet.
#[derive(Default)]
pub(crate) struct Pair(Option<Vec<u8>>);

/// What a key after Ctrl-K does.
pub(crate) enum Taken {
    /// Another one is to come.
    First(Pair),
    Text(Vec<u8>),
    Nothing,
}

fn scalar(text: &[u8]) -> Option<char> {
    std::str::from_utf8(text).ok()?.chars().next()
}

/// The character that two others stand for, or the second one where they stand for none.
fn joined(editor: &Editor, first: &[u8], second: &[u8]) -> Vec<u8> {
    let (Some(a), Some(b)) = (scalar(first), scalar(second)) else {
        return second.to_vec();
    };
    let known = match a {
        // A space gives the other one its highest bit.
        ' ' if b.is_ascii() => char::from_u32(b as u32 | 0x80),
        _ => editor.digraph(a, b),
    };
    known.map_or(second.to_vec(), |c| c.to_string().into_bytes())
}

impl Pair {
    /// What the screen shows at the cursor.
    pub(crate) fn sign(&self) -> &[u8] {
        self.0.as_deref().unwrap_or(b"?")
    }

    /// The keys so far.
    pub(crate) fn keys(&self) -> Vec<Key> {
        let first = self.0.iter().flatten().map(|&b| Key::Byte(b));
        std::iter::once(Key::Byte(11)).chain(first).collect()
    }

    pub(crate) fn take(self, editor: &Editor, key: &Key, character: &[u8]) -> Taken {
        let typed = match key {
            Key::Escape | Key::Byte(3) => return Taken::Nothing,
            Key::Enter => b"\r",
            Key::Byte(_) => character,
            // The name of a key that is no character.
            _ if self.0.is_none() => {
                let mut keys = Vec::new();
                encode(key, &mut keys);
                return match keys.is_empty() {
                    true => Taken::Nothing,
                    false => Taken::Text(bu_lines::shown_keys(&keys)),
                };
            }
            _ => return Taken::Nothing,
        };
        match self.0 {
            None => Taken::First(Self(Some(typed.to_vec()))),
            Some(first) => Taken::Text(joined(editor, &first, typed)),
        }
    }
}

impl Visual {
    /// With digraph, a character that comes after another one and a backspace can stand for
    /// one with it.
    pub(crate) fn after_erased(&self, erased: &[u8], character: &[u8]) -> Option<Vec<u8>> {
        let (a, b) = (scalar(erased)?, scalar(character)?);
        let c = self.editor.digraph(a, b)?;
        Some(c.to_string().into_bytes())
    }
}
