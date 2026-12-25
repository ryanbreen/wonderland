//! The question about a file that another editor has open, or that one did not save before it
//! ended: Vim's reference manual, recover.txt, ATTENTION.
use crate::display::one_row;
use crate::edit::Visual;
use bu_lines::Opener;
use bu_screen::Key;
use std::io;

pub(crate) struct Notice {
    opener: Opener,
    /// The file and the window that a command went away from, or none when vi starts.
    from: Option<(usize, usize)>,
}

/// What was said of the first file, the commands of the command line, and whether the cursor
/// starts in the first column.
type Beginning = (Vec<u8>, Vec<Vec<u8>>, bool);

#[derive(Default)]
pub(crate) struct Notices {
    current: Option<Notice>,
    /// What waits for the answer when vi starts.
    beginning: Option<Beginning>,
    /// Whether the answer was not to open the first file.
    pub(crate) refused: bool,
}

impl Notices {
    pub(crate) fn asks(&self) -> bool {
        self.current.is_some()
    }
}

const KEYS: &str = "[O]pen Read-Only, (E)dit anyway, (R)ecover, (Q)uit, (A)bort: ";
const MORE_KEYS: &str =
    "[O]pen Read-Only, (E)dit anyway, (R)ecover, (D)elete it, (Q)uit, (A)bort: ";

/// Say in what was said of a file that it is only to be read.
fn protected(note: &mut Vec<u8>) {
    if let Some(end) = note.windows(2).rposition(|two| two == b"\" ") {
        // It comes before what else is in brackets.
        let blank = usize::from(note.get(end + 2) == Some(&b'['));
        note.splice(end + 1..end + 1 + blank, *b" [readonly]");
    }
}

impl Visual {
    /// Run the commands of the command line, after the question about the first file.
    pub(crate) fn begin_session(&mut self, note: Vec<u8>, commands: Vec<Vec<u8>>, first: bool) {
        self.meet(None);
        if self.notices.asks() {
            self.notices.beginning = Some((note, commands, first));
        } else {
            self.start(note, commands, first);
        }
    }

    /// The file and the window that the next command starts in.
    pub(crate) fn origin_of_command(&self) -> (usize, usize) {
        (self.editor.number(), self.windows.current)
    }

    /// Ask about the file that was just read, if another editor has it.
    pub(crate) fn meet(&mut self, from: Option<(usize, usize)>) {
        if let Some(opener) = self.editor.take_opener() {
            self.notices.current = Some(Notice { opener, from });
        }
    }

    /// The question, which takes the whole screen.
    pub(crate) fn question(
        &self,
        rows: usize,
        cols: usize,
    ) -> Option<(Vec<Vec<u8>>, usize, usize)> {
        let opener = &self.notices.current.as_ref()?.opener;
        let name = [b"         file: ", self.editor.current_name()].concat();
        let yes = |yes: bool| if yes { "YES" } else { "no" };
        let process = format!(
            "   process ID: {}{}",
            opener.process,
            if opener.running {
                " (STILL RUNNING)"
            } else {
                ""
            }
        );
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
        let keys = if opener.running { KEYS } else { MORE_KEYS };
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
        Some((screen, row, col))
    }

    /// Do what a key says about the file. Measured: a key that is not one of the answers does
    /// nothing, and Escape is to edit it.
    pub(crate) fn answer_notice(&mut self, key: &Key, out: &mut dyn io::Write) {
        let Some(notice) = self.notices.current.take() else {
            return;
        };
        let byte = match key {
            Key::Escape => b'e',
            Key::Enter => b'o',
            Key::Byte(3) => b'q',
            Key::Byte(byte) => byte.to_ascii_lowercase(),
            _ => 0,
        };
        let mut said = None;
        let done = match byte {
            b'e' => Ok(()),
            b'o' => {
                self.editor.protect();
                protected(&mut self.message);
                if let Some((note, ..)) = &mut self.notices.beginning {
                    protected(note);
                }
                Ok(())
            }
            b'r' => {
                said = Some("Recovery completed. Look at the text before you save it.");
                self.ex(b"recover!", out)
            }
            b'd' if !notice.opener.running => {
                let done = self.editor.delete_copy(&notice.opener);
                self.meet(notice.from);
                if done.is_ok() && self.notices.asks() {
                    // There is an older copy, which can have other edits.
                    return;
                }
                done
            }
            b'q' | b'a' => {
                self.editor.drop_rest();
                return self.turn_back(notice.from, out);
            }
            _ => {
                self.notices.current = Some(notice);
                return;
            }
        };
        if let Some((note, mut commands, first)) = self.notices.beginning.take() {
            if done.is_err() {
                commands.clear();
            }
            self.start(note, commands, first);
        }
        match (done, said) {
            (Err(_), _) => self.editor.drop_rest(),
            (Ok(()), Some(said)) => self.say(said),
            _ => {}
        }
        // The commands and the keys that waited come now.
        if let Err(error) = done.and_then(|()| self.go_on(out)) {
            let error = self.editor.explain(error);
            self.say(error);
        }
    }

    /// Go back to where the file was opened, or leave if that is where vi started.
    fn turn_back(&mut self, from: Option<(usize, usize)>, out: &mut dyn io::Write) {
        let number = self.editor.number();
        let Some((file, window)) = from else {
            self.notices.refused = true;
            let _ = self.ex(b"qall!", out);
            return;
        };
        let back = match (window == self.windows.current, file == number) {
            (false, _) => "close!".to_owned(),
            (_, true) => "enew!".to_owned(),
            _ => format!("buffer! {file}"),
        };
        let result = self.ex(back.as_bytes(), out);
        if result.is_err() {
            // That file or that window is gone.
            let _ = self.ex(b"enew!", out);
        }
        if file != number {
            // Another window can still show it.
            let _ = self.ex(format!("bunload! {number}").as_bytes(), out);
        }
        // Nobody asks again about a file that was here before.
        let _ = self.editor.take_opener();
        self.unsay();
    }
}
