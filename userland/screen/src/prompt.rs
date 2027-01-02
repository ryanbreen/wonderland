//! Questions in the last row of a region: a line to edit, one key, or yes and no.
use crate::model::{Action, Context, Id, Over, Session};
use bu_mux::text;

/// What is done with the answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    /// Command lines after the colon.
    Command,
    /// A command, which gets the answer as its last word, whatever it is.
    Word(Action),
    /// The same, but an empty answer is none.
    Filled(Action),
    /// One key, which is the last word of the command.
    Key(Action),
    /// `y` runs the command, for the window that was asked about.
    Sure(Action, Option<Id>),
    /// Two characters.
    Digraph,
    /// The name of a variable, whose value comes next.
    Variable,
    /// What to look for in copy mode, forward or back.
    Search(bool),
    /// The first and the second time of a new password.
    NewPassword(Option<String>),
}

pub struct Prompt {
    pub label: String,
    pub ask: Ask,
    pub input: Vec<char>,
    pub at: usize,
    /// The answer is not shown.
    pub secret: bool,
    /// Which of the older lines is there now.
    recalled: usize,
    /// What was typed before old lines were looked at.
    kept: Vec<char>,
}

impl Prompt {
    pub fn new(label: &str, ask: Ask, input: &str) -> Self {
        let input: Vec<char> = input.chars().collect();
        Self {
            label: label.to_owned(),
            secret: matches!(ask, Ask::NewPassword(_)),
            ask,
            at: input.len(),
            input,
            recalled: 0,
            kept: Vec::new(),
        }
    }

    /// What is shown, and how many columns come before the cursor.
    pub fn shown(&self, width: usize) -> (String, usize) {
        if self.secret {
            return (self.label.clone(), text::width(&self.label));
        }
        let before: String = self
            .label
            .chars()
            .chain(self.input[..self.at].iter().copied())
            .collect();
        let whole: String = before
            .chars()
            .chain(self.input[self.at..].iter().copied())
            .collect();
        // A long line moves to the left, so that the cursor stays in the row.
        let mut skip = 0;
        let mut chars = whole.chars();
        while text::width(&before).saturating_sub(skip) >= width {
            match chars.next() {
                Some(c) => skip += text::columns(c),
                None => break,
            }
        }
        (chars.collect(), text::width(&before).saturating_sub(skip))
    }
}

impl Session {
    /// Ask something in the region with the focus.
    pub fn ask(&mut self, id: Id, label: &str, ask: Ask, input: &str) {
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        let width = display.region().w;
        let least = text::width(label) + 1;
        if width < least {
            return self.tell(id, &format!("Width {} chars too small", least - width));
        }
        display.message = None;
        display
            .region_mut()
            .over
            .push(Over::Prompt(Prompt::new(label, ask, input)));
        display.dirty = true;
    }

    fn close_prompt(&mut self, id: Id) -> Option<Prompt> {
        let display = self.displays.get_mut(&id)?;
        display.dirty = true;
        let over = &mut display.region_mut().over;
        match over.pop() {
            Some(Over::Prompt(prompt)) => Some(prompt),
            Some(other) => {
                over.push(other);
                None
            }
            None => None,
        }
    }

    /// One character for a prompt, or a sequence that stands for a key. The answer is how many bytes it was.
    pub fn prompt_key(&mut self, id: Id, typed: &[u8]) -> usize {
        self.dirty(id);
        let Some(Over::Prompt(prompt)) = self
            .displays
            .get_mut(&id)
            .and_then(|display| display.over())
        else {
            return 1;
        };
        let sequence = [
            ("\x1b[D", 2),
            ("\x1bOD", 2),
            ("\x1b[C", 6),
            ("\x1bOC", 6),
            ("\x1b[A", 16),
            ("\x1bOA", 16),
            ("\x1b[B", 14),
            ("\x1bOB", 14),
            ("\x1b[1~", 1),
            ("\x1b[4~", 5),
            ("\x1b[3~", 4u8),
        ];
        let (key, length) = match sequence
            .iter()
            .find(|(bytes, _)| typed.starts_with(bytes.as_bytes()))
        {
            Some((bytes, key)) => (*key, bytes.len()),
            None => (
                typed[0],
                match typed[0] {
                    0xc2..=0xdf => 2,
                    0xe0..=0xef => 3,
                    0xf0..=0xf4 => 4,
                    _ => 1,
                }
                .min(typed.len()),
            ),
        };
        let part = text::from_bytes(&typed[..length]);
        match &prompt.ask {
            Ask::Sure(action, window) => {
                let (action, window) = (action.clone(), *window);
                match key {
                    b'y' | b'Y' => {
                        self.close_prompt(id);
                        let own = self.context_of(id);
                        // The window can have ended before the answer.
                        if window.is_none_or(|window| self.windows.contains_key(&window)) {
                            self.act(
                                &Context {
                                    sure: true,
                                    window: window.or(own.window),
                                    ..own
                                },
                                &action,
                            );
                        }
                    }
                    _ => {
                        self.close_prompt(id);
                    }
                }
                return length;
            }
            Ask::Key(action) => {
                let action = action.clone();
                self.close_prompt(id);
                if !matches!(key, 27 | 7 | 3) {
                    self.answer_word(id, &action, &part);
                }
                return length;
            }
            Ask::Digraph => {
                if matches!(key, 27 | 7 | 3) {
                    self.close_prompt(id);
                    return length;
                }
                prompt.input.extend(part.chars());
                prompt.at = prompt.input.len();
                let done = matches!(key, b'\r' | b'\n');
                if done {
                    prompt.input.pop();
                }
                // A number, in octal digits or after `U+` or `0x`, is longer.
                let numeric =
                    prompt.input.first() == Some(&'0') || prompt.input.starts_with(&['U', '+']);
                let most = if !numeric {
                    2
                } else if prompt.input.get(1).is_some_and(|c| c.is_digit(8)) {
                    4
                } else {
                    8
                };
                if done || prompt.input.len() >= most {
                    let input: String = prompt.input.iter().collect();
                    self.close_prompt(id);
                    self.enter_digraph(id, &input);
                }
                return length;
            }
            _ => {}
        }
        match key {
            b'\r' | b'\n' => {
                let Some(prompt) = self.close_prompt(id) else {
                    return length;
                };
                let input: String = prompt.input.iter().collect();
                if prompt.ask == Ask::Command && !input.is_empty() {
                    self.typed_lines.retain(|line| *line != input);
                    self.typed_lines.push(input.clone());
                    if self.typed_lines.len() > 100 {
                        self.typed_lines.remove(0);
                    }
                }
                self.answer(id, prompt.ask, &input);
            }
            27 | 7 | 3 => {
                self.close_prompt(id);
            }
            8 | 127 => {
                if prompt.at > 0 {
                    prompt.at -= 1;
                    prompt.input.remove(prompt.at);
                }
            }
            1 => prompt.at = 0,
            2 => prompt.at = prompt.at.saturating_sub(1),
            4 => {
                if prompt.at < prompt.input.len() {
                    prompt.input.remove(prompt.at);
                }
            }
            5 => prompt.at = prompt.input.len(),
            6 => prompt.at = (prompt.at + 1).min(prompt.input.len()),
            11 => prompt.input.truncate(prompt.at),
            21 => {
                prompt.input.clear();
                prompt.at = 0;
            }
            23 => {
                let word = prompt.input[..prompt.at]
                    .iter()
                    .rposition(|c| *c != ' ')
                    .and_then(|end| prompt.input[..end].iter().rposition(|c| *c == ' '))
                    .map_or(0, |at| at + 1);
                prompt.input.drain(word..prompt.at);
                prompt.at = word;
            }
            // There is nothing after what was typed last.
            14 if prompt.recalled == 0 => {}
            16 | 14 if prompt.ask == Ask::Command => {
                let lines = &self.typed_lines;
                if lines.is_empty() {
                    return length;
                }
                if prompt.recalled == 0 {
                    prompt.kept.clone_from(&prompt.input);
                }
                let to = if key == 16 {
                    (prompt.recalled + 1).min(lines.len())
                } else {
                    prompt.recalled.saturating_sub(1)
                };
                prompt.recalled = to;
                prompt.input = if to == 0 {
                    prompt.kept.clone()
                } else {
                    lines[lines.len() - to].chars().collect()
                };
                prompt.at = prompt.input.len();
            }
            0..32 => {}
            _ => {
                for c in part.chars() {
                    prompt.input.insert(prompt.at, c);
                    prompt.at += 1;
                }
            }
        }
        length
    }

    fn answer_word(&mut self, id: Id, action: &Action, word: &str) {
        let mut action = action.clone();
        action.words.push(word.to_owned());
        let context = self.context_of(id);
        self.act(&context, &action);
    }

    fn answer(&mut self, id: Id, ask: Ask, input: &str) {
        match ask {
            Ask::Command => {
                // Who types the whole name of a command is not asked again.
                let context = crate::model::Context {
                    sure: true,
                    ..self.context_of(id)
                };
                self.run_line(&context, input);
            }
            Ask::Word(action) => self.answer_word(id, &action, input),
            // A name that no window has is passed over without a word here.
            Ask::Filled(Action { name: "select", .. })
                if !matches!(input, "-" | ".")
                    && crate::parse::number(input).is_none()
                    && self.window_named(input).is_none() => {}
            Ask::Filled(action) => {
                if !input.is_empty() {
                    self.answer_word(id, &action, input);
                }
            }
            Ask::Variable => {
                if !input.is_empty() {
                    self.ask(
                        id,
                        &format!("Enter value for {input}: "),
                        Ask::Word(Action {
                            name: "setenv",
                            words: vec![input.to_owned()],
                        }),
                        "",
                    );
                }
            }
            Ask::Search(back) => self.search_for(id, input, back),
            Ask::NewPassword(first) => self.new_password(id, first, input),
            Ask::Key(_) | Ask::Sure(..) | Ask::Digraph => {}
        }
    }
}
