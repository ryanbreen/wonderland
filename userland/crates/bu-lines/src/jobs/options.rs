//! What a dictionary says of a job or a channel: Vim's reference manual, job-options and
//! channel-open.
use super::channel::{Mode, State, Which};
use crate::{
    texts::{about, DICT},
    value::Value,
    Editor, Result,
};
use Value::Number;

const WRONG: &str = "E475: Invalid argument:";
const WRONG_VALUE: &str = "E475: Invalid value for argument %s";

/// What the options are for, which says which of them there can be.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum For {
    Start,
    Terminal,
    /// ch_open() and ch_setoptions().
    Open,
    Change,
    /// job_setoptions().
    Job,
    /// ch_read() and ch_evalexpr(), and the like.
    Read,
    Send,
}

/// What each of the three parts of a program is connected with.
#[derive(Clone, Debug, Default)]
pub(crate) struct Side {
    pub mode: Option<Mode>,
    pub timeout: Option<i64>,
    pub callback: Option<Option<Value>>,
    pub io: Option<&'static str>,
    pub name: Option<Vec<u8>>,
    pub buffer: Option<i64>,
    /// "out_modifiable" and "out_msg".
    pub modifiable: Option<bool>,
    pub message: Option<bool>,
}
/// A terminal for a program: the number of its file, and its size.
#[derive(Clone, Debug, Default)]
pub(crate) struct Screen {
    pub file: usize,
    pub rows: usize,
    pub cols: usize,
    /// What the program gets after the lines that it reads.
    pub eof: Vec<u8>,
}
#[derive(Clone, Debug, Default)]
pub(crate) struct Wanted {
    pub all: Side,
    /// Those of the socket, the output, the errors, and the input.
    pub sides: [Side; 4],
    pub close: Option<Option<Value>>,
    pub exit: Option<Option<Value>>,
    pub keeps: Option<bool>,
    pub wait: i64,
    pub stop: Option<Vec<u8>>,
    pub env: Vec<(Vec<u8>, Vec<u8>)>,
    pub folder: Option<Vec<u8>>,
    pub pty: bool,
    pub top: Option<i64>,
    pub bottom: Option<i64>,
    pub part: Option<Which>,
    pub id: Option<i64>,
    /// The terminal that a file shows, for all that goes nowhere else.
    pub screen: Option<Screen>,
    /// Those that only a terminal has.
    pub terminal: Vec<(Vec<u8>, Value)>,
}

/// The names of the options that a terminal has besides: terminal.txt, term_start().
const OF_TERMINAL: &[&str] = &[
    "ansi_colors",
    "bufnr",
    "curwin",
    "eof_chars",
    "hidden",
    "norestore",
    "term_api",
    "term_cols",
    "term_finish",
    "term_highlight",
    "term_kill",
    "term_name",
    "term_opencmd",
    "term_rows",
    "tty_type",
    "vertical",
];

impl Editor {
    /// Read a dictionary with options.
    pub(crate) fn options_of(&mut self, given: Option<&Value>, what: For) -> Result<Wanted> {
        let mut wanted = Wanted::default();
        let dict = match given {
            None => return Ok(wanted),
            Some(Value::Dict(dict)) => dict.items.borrow().clone(),
            Some(_) => return Err(DICT),
        };
        for (key, value) in dict {
            let name = String::from_utf8_lossy(&key).into_owned();
            let unknown = || about(&key, WRONG);
            let bad = |value: &Value| about(value.text().unwrap_or_default(), WRONG);
            let starts = matches!(what, For::Start | For::Terminal);
            let of_channel = starts || matches!(what, For::Open | For::Change);
            let (side, rest) = match name.split_once('_') {
                Some(("out", rest)) => (Some(Which::Out), rest),
                Some(("err", rest)) => (Some(Which::Err), rest),
                Some(("in", rest)) => (Some(Which::In), rest),
                _ => (None, &name[..]),
            };
            let one = match side {
                Some(which) => &mut wanted.sides[which as usize],
                None => &mut wanted.all,
            };
            match (side, rest) {
                (_, "mode") if of_channel && what != For::Terminal => {
                    let mode = value.text().ok().and_then(|text| Mode::of(&text));
                    one.mode = Some(mode.ok_or_else(|| bad(&value))?);
                }
                (_, "timeout") if of_channel || matches!(what, For::Read | For::Send) => {
                    one.timeout = Some(value.number()?);
                }
                (None, "callback") if of_channel || what == For::Send => {
                    one.callback = Some(self.callback_or_none(&value)?);
                }
                (Some(Which::Out | Which::Err), "cb") if of_channel => {
                    one.callback = Some(self.callback_or_none(&value)?);
                }
                (Some(which), "io") if starts => {
                    let text = value.text()?;
                    let ways = ["pipe", "null", "file", "buffer", "out"];
                    let way = ways.into_iter().find(|way| way.as_bytes() == text);
                    let way = way.filter(|way| *way != "out" || which == Which::Err);
                    one.io = Some(way.ok_or_else(|| bad(&value))?);
                }
                (Some(_), "name") if starts => one.name = Some(value.text()?),
                (Some(_), "buf") if starts => one.buffer = Some(value.number()?),
                (Some(Which::Out | Which::Err), "modifiable") if starts => {
                    one.modifiable = Some(value.is_true()?);
                }
                (Some(Which::Out | Which::Err), "msg") if starts => {
                    one.message = Some(value.is_true()?);
                }
                (Some(Which::In), "top") if starts => wanted.top = Some(value.number()?),
                (Some(Which::In), "bot") if starts => wanted.bottom = Some(value.number()?),
                _ => match &name[..] {
                    "noblock" if of_channel && what != For::Terminal => drop(value.number()?),
                    "block_write" if starts => drop(value.number()?),
                    "waittime" if what == For::Open => wanted.wait = value.number()?,
                    "close_cb" if of_channel => {
                        wanted.close = Some(self.callback_or_none(&value)?);
                    }
                    "exit_cb" if starts || what == For::Job => {
                        wanted.exit = Some(self.callback_or_none(&value)?);
                    }
                    "drop" if of_channel => {
                        wanted.keeps = Some(match &value.text()?[..] {
                            b"never" => true,
                            b"auto" => false,
                            text => return Err(about([b"drop: ", text].concat(), WRONG_VALUE)),
                        });
                    }
                    "stoponexit" if starts || what == For::Job => wanted.stop = Some(value.text()?),
                    "env" if starts => {
                        let Value::Dict(dict) = &value else {
                            return Err(about("env", WRONG_VALUE));
                        };
                        for (name, value) in dict.items.borrow().iter() {
                            wanted.env.push((name.clone(), value.text()?));
                        }
                    }
                    "cwd" if starts => {
                        let folder = crate::files::expanded(&value.text()?);
                        if !crate::builtin::path_of(&folder).is_dir() {
                            return Err(about("cwd", WRONG_VALUE));
                        }
                        wanted.folder = Some(folder);
                    }
                    "pty" if what == For::Start => wanted.pty = value.is_true()?,
                    "part" if matches!(what, For::Read) => {
                        let text = value.text()?;
                        let parts = [(&b"out"[..], Which::Out), (b"err", Which::Err)];
                        let part = parts.into_iter().find(|(name, _)| *name == text);
                        let part = part
                            .ok_or_else(|| about([b"part: ", &text[..]].concat(), WRONG_VALUE))?;
                        wanted.part = Some(part.1);
                    }
                    "id" if what == For::Read => wanted.id = Some(value.number()?),
                    known if what == For::Terminal && OF_TERMINAL.contains(&known) => {
                        wanted.terminal.push((key.clone(), value));
                    }
                    _ => return Err(unknown()),
                },
            }
        }
        Ok(wanted)
    }
    /// A function to call, or none of them where there is an empty text or v:none.
    pub(super) fn callback_or_none(&mut self, value: &Value) -> Result<Option<Value>> {
        match value {
            Value::Text(text) if text.is_empty() => Ok(None),
            Value::Special(_) | Number(0) => Ok(None),
            value => self.callback(value).map(Some),
        }
    }
}

impl Wanted {
    /// Tell a channel what it is asked to do.
    pub(crate) fn apply(&self, state: &mut State) {
        for (at, part) in state.parts.iter_mut().enumerate() {
            for side in [&self.all, &self.sides[at]] {
                if let Some(mode) = side.mode {
                    part.mode = mode;
                }
                if let Some(timeout) = side.timeout {
                    part.timeout = timeout;
                }
            }
            if let Some(callback) = &self.sides[at].callback {
                part.callback = callback.clone();
            }
        }
        if let Some(callback) = &self.all.callback {
            state.callback = callback.clone();
        }
        if let Some(close) = &self.close {
            state.close = close.clone();
        }
        if let Some(keeps) = self.keeps {
            state.keeps = keeps;
        }
    }
}
