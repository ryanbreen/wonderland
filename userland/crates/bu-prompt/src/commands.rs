//! The built-in `bind`, and how the built-ins of the editor speak.
use crate::{
    editor::Editor,
    functions::{Function, FUNCTIONS},
    history::History,
    init::{self, Target},
    keymap::Binding,
    keys,
    settings::Switch,
};
use std::io;

type Bytes = Vec<u8>;

/// What a built-in writes. Each shell puts its own name and place before an error.
pub enum Said {
    /// The output of a built-in.
    Text(&'static str, Bytes),
    /// An error, or a warning, about something.
    About(Bytes, String),
    /// A warning while the editor has a line.
    Warning(Bytes, String),
    /// The synopsis of a built-in after a wrong use.
    Usage(&'static str, &'static str),
    /// A message of the editor, which has a name of its own.
    Whole(Bytes),
}

/// A shell with built-ins that this crate knows.
pub trait Speaks {
    /// Why a command stops before its end.
    type Stop;
    /// Write something. The result is the status, which is not 0 if output could not be written,
    /// and after a wrong use.
    fn say(&mut self, what: Said) -> Result<i32, Self::Stop>;
}

/// A shell with an editor whose keys can change.
pub trait Binds: Speaks {
    fn with_editor<T>(&mut self, use_them: impl FnOnce(&mut Editor, &mut History) -> T) -> T;
    /// Read a file of bindings.
    fn read_keys(&mut self, name: &[u8]) -> io::Result<()>;
}

const SYNOPSIS: &str = "[-lpsvPSVX] [-m keymap] [-f filename] [-q name] [-u name] [-r keyseq] \
                        [-x keyseq:shell-command] [keyseq:readline-function or readline-command]";
/// The letters that show something.
const SHOWS: &[u8] = b"lpsvPSVX";

/// The options of `bind`: what it shows, those with a value, and the operands.
struct Parsed<'a> {
    shown: Bytes,
    named: Vec<(u8, Bytes)>,
    rest: &'a [Bytes],
}

fn parse(args: &[Bytes]) -> Result<Parsed<'_>, (u8, &'static str)> {
    let mut own = Parsed {
        shown: Vec::new(),
        named: Vec::new(),
        rest: args,
    };
    while let Some(mut group) = own.rest.first().and_then(|word| word.strip_prefix(b"-")) {
        if group.is_empty() {
            break;
        }
        own.rest = &own.rest[1..];
        if group == b"-" {
            break;
        }
        while let Some((&letter, after)) = group.split_first() {
            group = after;
            if SHOWS.contains(&letter) {
                own.shown.push(letter);
                continue;
            }
            if !b"mfqurx".contains(&letter) {
                return Err((letter, "invalid option"));
            }
            let value = if !group.is_empty() {
                std::mem::take(&mut group).to_vec()
            } else if let Some((value, after)) = own.rest.split_first() {
                own.rest = after;
                value.clone()
            } else {
                return Err((letter, "option requires an argument"));
            };
            own.named.push((letter, value));
        }
    }
    Ok(own)
}

/// Whether `bind` with these arguments changes no key.
pub fn only_shows(args: &[Bytes]) -> bool {
    let changes = |(letter, _): &(u8, Bytes)| b"furx".contains(letter);
    parse(args).is_ok_and(|own| own.rest.is_empty() && !own.named.iter().any(changes))
}

/// `bind`, with the arguments after its name. The editor has read its init file. The result is
/// the status.
pub fn bind<S: Binds>(shell: &mut S, args: &[Bytes]) -> Result<i32, S::Stop> {
    let own = match parse(args) {
        Ok(own) => own,
        Err((letter, reason)) => {
            let subject = [b"bind: -", &[letter][..]].concat();
            shell.say(Said::About(subject, reason.into()))?;
            shell.say(Said::Usage("bind", SYNOPSIS))?;
            return Ok(2);
        }
    };
    let before = shell.with_editor(|editor, _| editor.target);
    let result = bind_with(shell, &own);
    if own.named.iter().any(|(letter, _)| *letter == b'm') {
        shell.with_editor(|editor, _| editor.target = before);
    }
    result
}

/// The keys and the command of `-x`, or why they are wrong.
fn command_of(text: &[u8]) -> Result<(&[u8], &[u8]), (Bytes, &'static str)> {
    let about = |reason| Err((text.to_vec(), reason));
    let Some(quoted) = text.strip_prefix(b"\"") else {
        return about("first non-whitespace character is not `\"'");
    };
    let no_end = |quote: u8| {
        let start = format!("no closing `{}' in ", char::from(quote)).into_bytes();
        Err(([&start[..], text].concat(), ""))
    };
    // Where a quote ends, past the characters after a backslash.
    let closing = |text: &[u8], quote: u8| {
        let mut end = 0;
        while end < text.len() && text[end] != quote {
            end += if text[end] == b'\\' { 2 } else { 1 };
        }
        Some(end).filter(|&end| end < text.len())
    };
    let Some(end) = closing(quoted, b'"') else {
        return no_end(b'"');
    };
    let (keys, after) = (&quoted[..end], quoted[end + 1..].trim_ascii_start());
    let Some(command) = after.strip_prefix(b":") else {
        return about("missing colon separator");
    };
    // The command can be in quotes, and what is inside stays as it is.
    let command = command.trim_ascii_start();
    if let Some((&quote @ (b'"' | b'\''), inside)) = command.split_first() {
        return match closing(inside, quote) {
            Some(end) => Ok((keys, &inside[..end])),
            None => no_end(quote),
        };
    }
    Ok((keys, command))
}

fn bind_with<S: Binds>(shell: &mut S, own: &Parsed) -> Result<i32, S::Stop> {
    let value = |wanted| {
        let mut all = own.named.iter().rev();
        all.find(|(letter, _)| *letter == wanted)
            .map(|(_, value)| value)
    };
    // A reason is empty if the subject says everything.
    let refuse = |shell: &mut S, start: &str, what: &[u8], reason: &str| {
        let subject = [b"bind: ", start.as_bytes(), what].concat();
        shell.say(Said::About(subject, reason.into()))?;
        Ok(1)
    };
    let quoted = |name: &[u8]| [b"`", name, b"'"].concat();
    if let Some(name) = value(b'm') {
        match Target::named(name) {
            Some(target) => shell.with_editor(|editor, _| editor.target = target),
            None => return refuse(shell, "", &quoted(name), "invalid keymap name"),
        }
    }
    let (target, convert, out) = shell.with_editor(|editor, history| {
        let target = editor.target;
        let mut out = Vec::new();
        for letter in b"lpPsSvVX".iter().filter(|own_| own.shown.contains(own_)) {
            let limit = history.limit().map_or(-1, |limit| limit as i64);
            out.extend(match letter {
                b'l' => {
                    let names = FUNCTIONS.iter().map(|(name, _)| format!("{name}\n"));
                    names.collect::<String>().into()
                }
                b'p' | b'P' => init::functions(editor, target, *letter == b'p'),
                b's' | b'S' => init::macros(editor, target, *letter == b's'),
                b'v' | b'V' => init::variables(editor, limit, *letter == b'v'),
                _ => init::commands(editor, target),
            });
        }
        (target, editor.settings.is(Switch::ConvertMeta), out)
    });
    let mut status = shell.say(Said::Text("bind", out))?;
    if let Some(name) = value(b'f') {
        if let Err(error) = shell.read_keys(name) {
            let reason = format!("cannot read: {}", bu_diag::file_error(&error));
            return refuse(shell, "", name, &reason);
        }
    }
    if let Some(name) = value(b'q') {
        let Some(function) = Function::named(name) else {
            return refuse(shell, "", &quoted(name), "unknown function name");
        };
        let keys = shell.with_editor(|editor, _| editor.sequences(target, function));
        let name = String::from_utf8_lossy(name);
        let text = if keys.is_empty() {
            status = 1;
            format!("{name} is not bound to any keys.\n")
        } else {
            let more = if keys.len() > 5 { ", ..." } else { "." };
            let keys: Vec<_> = keys
                .iter()
                .take(5)
                .map(|keys| format!("\"{keys}\""))
                .collect();
            format!("{name} can be invoked via {}{more}\n", keys.join(", "))
        };
        status = status.max(shell.say(Said::Text("bind", text.into()))?);
    }
    if let Some(name) = value(b'u') {
        let Some(function) = Function::named(name) else {
            return refuse(shell, "", &quoted(name), "unknown function name");
        };
        shell.with_editor(|editor, _| {
            editor
                .map_mut(target.mode)
                .unbind_all(target.start, function);
        });
    }
    let whole = |keys: &[u8]| [target.start, &keys::parse(keys, convert)].concat();
    if let Some(keys) = value(b'r') {
        shell.with_editor(|editor, _| editor.map_mut(target.mode).unbind(&whole(keys)));
    }
    for (_, text) in own.named.iter().filter(|(letter, _)| *letter == b'x') {
        match command_of(text.trim_ascii_start()) {
            Ok((keys, command)) => shell.with_editor(|editor, _| {
                let binding = Binding::Command(command.to_vec());
                editor.map_mut(target.mode).bind(&whole(keys), binding);
            }),
            Err((subject, reason)) => return refuse(shell, "", &subject, reason),
        }
    }
    for word in own.rest {
        let result = shell.with_editor(|editor, history| init::apply(editor, history, word));
        if let Err(message) = result {
            shell.say(Said::Whole([b"readline: ", &message[..], b"\n"].concat()))?;
        }
    }
    Ok(status)
}
