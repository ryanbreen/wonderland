//! The search that goes on with each letter that is typed (C-s and C-r). What each key does
//! follows what the reference showed for the same keys; suite/README.md has the notes.
use super::{Found, Reader, Search};
use bu_screen::Key;
use std::ops::Range;

/// Where the search was before a key, for the key that takes it back.
struct Step {
    /// Whether the key was a letter.
    letter: bool,
    letters: usize,
    back: bool,
    failing: bool,
    found: Range<usize>,
    history: usize,
    top: usize,
    point: usize,
}

pub(super) struct Typed {
    text: Vec<u8>,
    back: bool,
    failing: bool,
    /// The match under the cursor, or the place where the search starts.
    found: Range<usize>,
    steps: Vec<Step>,
    /// The search that was there before, for one that is given up.
    before: Option<Search>,
}

impl Typed {
    pub fn prompt(&self, literal: bool) -> Vec<u8> {
        let failing = if self.failing { "Failing " } else { "" };
        let kind = if literal { "" } else { "Regexp " };
        let back = if self.back { " backward" } else { "" };
        let mut line = format!("{failing}{kind}I-search{back}: ").into_bytes();
        line.extend_from_slice(&self.text);
        line
    }
}

impl Reader<'_> {
    pub(super) fn start_typed(&mut self, back: bool) {
        let point = self.view.point;
        self.typed = Some(Typed {
            text: Vec::new(),
            back,
            failing: false,
            found: point..point,
            steps: Vec::new(),
            before: self.search.take(),
        });
    }

    /// A key while such a search goes on.
    pub(super) fn type_on(&mut self, key: Key) {
        let Some(mut typed) = self.typed.take() else {
            return;
        };
        let step = Step {
            letter: matches!(key, Key::Byte(b' '..=b'~' | 0x80..)),
            letters: typed.text.len(),
            back: typed.back,
            failing: typed.failing,
            found: typed.found.clone(),
            history: self.history.len(),
            top: self.view.top,
            point: self.view.point,
        };
        match key {
            Key::Byte(key @ (18 | 19)) => {
                typed.back = key == 18;
                let is_first = typed.steps.is_empty();
                if typed.text.is_empty() {
                    let last = typed.before.as_ref();
                    typed.text = last.map_or_else(Vec::new, |s| s.text.clone().into_bytes());
                }
                typed.steps.push(step);
                if !typed.text.is_empty() {
                    // The text of the last search can be at the cursor, for C-r too.
                    let from = self.view.point + usize::from(typed.back && is_first);
                    self.seek(&mut typed, from, true);
                }
            }
            Key::Byte(byte @ (b' '..=b'~' | 0x80..)) => {
                // A character of several bytes comes as several keys, and is one step.
                let part =
                    |text: &[u8]| std::str::from_utf8(text).is_err_and(|e| e.error_len().is_none());
                if !part(&typed.text) {
                    typed.steps.push(step);
                }
                typed.text.push(byte);
                if part(&typed.text) {
                    self.typed = Some(typed);
                    return;
                }
                let from = typed.found.start + usize::from(typed.back);
                self.seek(&mut typed, from, false);
            }
            Key::Backspace | Key::Delete | Key::Byte(8) => {
                // The last character goes, with the moves to other matches after it.
                while let Some(step) = typed.steps.pop() {
                    let done = step.letter;
                    self.take_back(&mut typed, step);
                    if done {
                        break;
                    }
                }
            }
            Key::Byte(7) if typed.failing => {
                while let Some(step) = typed.steps.pop() {
                    self.take_back(&mut typed, step);
                    if !typed.failing {
                        break;
                    }
                }
            }
            Key::Byte(7) => {
                typed.steps.truncate(1);
                if let Some(first) = typed.steps.pop() {
                    self.take_back(&mut typed, first);
                }
                self.search = typed.before;
                return;
            }
            _ => {
                // The search ends here, and } goes on with it.
                if self.search.is_none() {
                    self.search = typed.before;
                }
                let is_behind = !typed.back && !typed.found.is_empty();
                self.behind = is_behind.then_some(typed.found.end);
                return;
            }
        }
        self.typed = Some(typed);
    }

    /// Search from a byte of this node: forward from it, or back from the one before it. The
    /// same text `again` goes past a match without letters at the cursor.
    fn seek(&mut self, typed: &mut Typed, from: usize, again: bool) {
        let text = String::from_utf8_lossy(&typed.text).into_owned();
        typed.failing = match self.pattern(&text, false) {
            Ok(pattern) => {
                self.search = Some(Search { text, pattern });
                let mut found = self.look(!typed.back, from);
                let here = self.view.point;
                let stays = |f: &Found| f.node.is_none() && f.at == (here..here);
                if again && found.as_ref().is_some_and(stays) {
                    let next = if typed.back {
                        here
                    } else {
                        let next = self.view.step(here, true);
                        next.unwrap_or(self.view.page.text.len())
                    };
                    found = self.look(!typed.back, next);
                }
                match found {
                    Some(found) => {
                        typed.found = found.at.clone();
                        let point = if typed.back {
                            found.at.start
                        } else {
                            found.at.end
                        };
                        self.jump(found.node, point);
                        false
                    }
                    None => true,
                }
            }
            // It can be the start of an expression, such as [a.
            Err(_) => true,
        };
        self.marked = !typed.failing;
    }

    fn take_back(&mut self, typed: &mut Typed, step: Step) {
        while self.history.len() > step.history {
            let Some(view) = self.history.pop() else {
                break;
            };
            self.view = view;
        }
        self.view.point = step.point;
        self.view.top = step.top.min(self.view.rows.len() - 1);
        let height = self.height();
        self.view.show_point(height);
        typed.text.truncate(step.letters);
        typed.back = step.back;
        typed.failing = step.failing;
        typed.found = step.found;
        // The marks are those of the text that is left.
        let text = String::from_utf8_lossy(&typed.text).into_owned();
        let pattern = self.pattern(&text, false).ok();
        self.search = pattern
            .filter(|_| !text.is_empty())
            .map(|pattern| Search { text, pattern });
        self.marked = self.search.is_some() && !typed.failing;
    }
}
