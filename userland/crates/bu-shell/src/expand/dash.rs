//! The parameters of dash. It joins those of `$@` and `$*` before an operation
//! changes them, and a text that takes their place is a part like any other.
use super::*;

/// The pattern with each `^` after a `[` as itself, since only `!` negates here.
pub(super) fn settled(pattern: &Text) -> Text {
    let mut text = pattern.clone();
    for at in 1..text.bytes.len() {
        let opens = text.bytes[at - 1] == b'[' && text.flags[at - 1] & QUOTED == 0;
        if opens && text.bytes[at] == b'^' {
            text.flags[at] = QUOTED;
        }
    }
    text
}

/// Cut the values where their text, with an end between two of them, matches.
/// A pattern only sees the text up to the next end.
fn cut(values: &[Bytes], pattern: &Pattern, suffix: bool, longest: bool) -> Vec<Bytes> {
    let text = values.join(&0);
    let end = |from: usize| {
        let rest = text[from..].iter().position(|&b| b == 0);
        rest.map_or(text.len(), |len| from + len)
    };
    let first = end(0);
    let fits = |&at: &usize| match suffix {
        true => pattern.matches(&text[at..end(at)]),
        false => pattern.matches(&text[..at.min(first)]),
    };
    // From the start, the search ends where the first value does.
    let place = match suffix == longest {
        true => (0..=first).find(fits),
        false => (0..=text.len()).rev().find(fits),
    };
    let kept = match place {
        Some(at) if suffix => &text[..at],
        Some(at) => &text[at..],
        None => &text[..],
    };
    kept.split(|&b| b == 0).map(<[u8]>::to_vec).collect()
}

/// Where the text goes on after a separator that starts it and is no white
/// space.
pub(super) fn after_separator(separators: &Separators, text: &Text) -> Option<usize> {
    let blanks = (0..text.bytes.len()).take_while(|&at| separators.is_blank(text, at));
    let at = blanks.count();
    let width = (at < text.bytes.len()).then(|| separators.other(text, at));
    width.flatten().map(|width| at + width)
}

/// Whether the text ends in a word, as opposed to such a separator. Without
/// either, there is no answer.
pub(super) fn is_open(separators: &Separators, text: &Text) -> Option<bool> {
    let mut places = (0..text.bytes.len()).rev();
    let last = places.find(|&at| !separators.is_blank(text, at))?;
    Some(separators.other(text, last).is_none())
}

impl Shell {
    pub(super) fn dash_param(
        &mut self,
        param: &Param,
        flags: u8,
        out: &mut Output,
    ) -> Flow<Produced> {
        let result = if flags & QUOTED != 0 { QUOTED } else { SPLIT };
        let every = match param.name {
            Name::Special(b @ (b'@' | b'*')) => Some(b),
            _ => None,
        };
        let value = match every {
            Some(_) => Some(self.parameters.join(&self.joint()[..])),
            None => self.parameter(&param.name)?,
        };
        let refused = |shell: &mut Self, reason: &[u8]| {
            let name = spelled(&param.name);
            shell.error(&[&name[..], b": ", reason].concat());
            Err(shell.abort())
        };
        let absent = value.is_none() && every.is_none();
        if absent && self.option(Opt::NoUnset) && !matches!(param.op, Op::Test { .. } | Op::Bad(_))
        {
            return refused(self, b"parameter not set");
        }
        // Whether each parameter becomes a field of its own.
        let apart = every.is_some_and(|b| flags & QUOTED == 0 || b == b'@') && out.splits();
        if absent && matches!(param.op, Op::Trim { .. }) {
            return Ok(Produced::Something);
        }
        match &param.op {
            Op::Value => match every {
                Some(every) => return self.emit(every, self.parameters.to_vec(), flags, out),
                None => out.text.extend(&value.unwrap_or_default(), result),
            },
            Op::Length => {
                let length = value.map_or(0, |value| value.len()).to_string();
                out.text.extend(length.as_bytes(), result);
            }
            Op::Trim {
                suffix,
                longest,
                pattern,
            } if apart && self.parameters.len() > 1 => {
                let text = settled(&self.expand_one(&pattern.0, 0)?);
                let values = cut(&self.parameters, &self.exact(&text), *suffix, *longest);
                return self.emit(every.unwrap_or_default(), values, flags, out);
            }
            Op::Trim { .. } => {
                let mut value = [value.unwrap_or_default()];
                self.change(b"", &param.op, &mut value)?;
                out.text.extend(&value[0], result);
            }
            Op::Test {
                colon,
                action,
                word,
            } => {
                // All parameters together are never unset. In
                // quotes, two of them have something between them.
                let apart = flags & QUOTED != 0 && self.parameters.len() > 1;
                let empty = |value: &Bytes| *colon && value.is_empty() && !apart;
                let missing = match every {
                    Some(_) => value.as_ref().is_some_and(empty),
                    None => value
                        .as_ref()
                        .is_none_or(|value| *colon && value.is_empty()),
                };
                match (action, missing) {
                    (b'+', true) => {}
                    (b'+', false) | (b'-', true) => {
                        for part in &word.0 {
                            self.part(part, result, out)?;
                        }
                    }
                    (b'=', true) => {
                        let Name::Var(name) = &param.name else {
                            return refused(self, b"bad variable name");
                        };
                        let value = self.expand_at(Role::Value, &word.0, flags & QUOTED)?;
                        self.assign(name, value.bytes.clone())?;
                        out.text.extend(&value.bytes, result);
                    }
                    (b'?', true) => {
                        let mut message = self.expand_one(&word.0, flags & QUOTED)?.bytes;
                        if word.0.is_empty() {
                            message = b"parameter not set".to_vec();
                            message.extend(if *colon { &b" or null"[..] } else { b"" });
                        }
                        return refused(self, &message);
                    }
                    _ => match every {
                        Some(every) if !self.parameters.is_empty() => {
                            return self.emit(every, self.parameters.to_vec(), flags, out)
                        }
                        _ => out.text.extend(&value.unwrap_or_default(), result),
                    },
                }
            }
            _ => {
                self.error(b"Bad substitution");
                return Err(self.abort());
            }
        }
        Ok(Produced::Something)
    }
}
