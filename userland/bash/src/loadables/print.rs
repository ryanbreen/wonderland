//! `getconf`, `print`, `printenv`, and `push`.
use super::{fail, failed, has, line, options, path};
use bu_shell::loadable::{
    expand_echo, explain, loadable, number, push as push_shell, usage, write_formatted, write_out,
    write_out_to, Bytes, Flow, Loadable, Shell,
};
use getconf::{ask, names, Answer};
use std::path::Path;

pub const GETCONF: Loadable = loadable(
    "getconf",
    getconf,
    "getconf -[ah] or getconf [-v spec] sysvar or getconf [-v spec] pathvar pathname",
    "Print limits and other settings of the system.",
    "Options:\n\
    \x20 -a       Print all of them\n\
    \x20 -h       Show this help\n\
    \x20 -v SPEC  Accepted, and changes nothing\n\n\
     Exit status:\n\
     0, 1 if nothing has the name or it has no value, or 2 after a wrong option.\n",
);

/// What the command of the same name does not know.
const MORE: [(&str, &str); 2] = [
    ("INT_BIT", "32"),
    (
        "SIZE_MAX",
        if usize::BITS == 64 {
            "18446744073709551615"
        } else {
            "4294967295"
        },
    ),
];
/// What it knows and this one does not.
const LESS: [&str; 4] = [
    "GNU_LIBC_VERSION",
    "GNU_LIBPTHREAD_VERSION",
    "NPROCESSORS_CONF",
    "NPROCESSORS_ONLN",
];

fn getconf(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    const LINE: &str = "-[ah] or getconf [-v spec] sysvar or getconf [-v spec] pathvar pathname";
    let (options, words) = options!(shell, args, b"ahv:", LINE);
    if has(&options, b'h') {
        return explain(shell, b"getconf");
    }
    if has(&options, b'a') && words.is_empty() {
        let mut text = Vec::new();
        let own = names().filter(|name| !LESS.contains(name));
        let hidden = [
            "LLONG_MAX",
            "LLONG_MIN",
            "LONG_MAX",
            "LONG_MIN",
            "ULLONG_MAX",
        ];
        for name in own.chain(hidden).chain(MORE.map(|(name, _)| name)) {
            let value = find(name, None).or_else(|_| find(name, Some(Path::new("/"))));
            let value = value.ok().flatten().unwrap_or(b"undefined".to_vec());
            text.extend(format!("{name:<35}").into_bytes());
            text.extend(value);
            text.push(b'\n');
        }
        return write_out(shell, b"getconf", &text);
    }
    let (name, file) = match words {
        [name] if !has(&options, b'a') => (name, None),
        [name, file] if !has(&options, b'a') => (name, Some(path(file))),
        _ => return Ok(usage(shell, "getconf", LINE)),
    };
    let known = std::str::from_utf8(name)
        .ok()
        .filter(|name| !LESS.contains(name));
    match known.map_or(Err(Missing::Name), |name| find(name, file)) {
        Ok(value) => {
            let status = i32::from(value.is_none());
            let text = value.as_deref().unwrap_or(b"undefined");
            Ok(line(shell, "getconf", text)?.max(status))
        }
        Err(Missing::Name) => Ok(fail(shell, &[b"getconf: ", name, b": unknown variable"])),
        Err(Missing::Path) => Ok(usage(shell, "getconf", LINE)),
        Err(Missing::Value(error)) => {
            let shown = words.last().map_or(&b""[..], |word| word);
            Ok(failed(shell, &[b"getconf: ", shown], &error))
        }
    }
}

enum Missing {
    Name,
    /// There is one too few, or one too many.
    Path,
    Value(std::io::Error),
}

fn find(name: &str, path: Option<&Path>) -> Result<Option<Bytes>, Missing> {
    if let Some((_, value)) = MORE.iter().find(|(own, _)| *own == name) {
        return Ok(Some(value.as_bytes().to_vec()));
    }
    if path.is_some() && !matches!(ask(name, None), Answer::NeedsPath | Answer::Unknown) {
        return Err(Missing::Path);
    }
    match ask(name, path) {
        Answer::Unknown => Err(Missing::Name),
        Answer::NeedsPath => Err(Missing::Path),
        Answer::Value(value) => value.map_err(Missing::Value),
    }
}

pub const PRINT: Loadable = loadable(
    "print",
    print,
    "print [-Rnprs] [-u unit] [-f format] [arguments]",
    "Print the ARGUMENTS with spaces between them and an end of line.",
    "A backslash starts the escapes that `echo -e` has, but an octal number has no 0\n\
     before it. After \\c, nothing more is printed.\n\n\
     Options:\n\
    \x20 -f FORMAT  Print them as printf does\n\
    \x20 -n         Leave out the end of line\n\
    \x20 -p         Accepted, and changes nothing\n\
    \x20 -R         Leave escapes as they are, and take no more options but one -n\n\
    \x20 -r         Leave escapes as they are\n\
    \x20 -s         Accepted, and changes nothing\n\
    \x20 -u FD      Print to this descriptor\n\n\
     Exit status:\n\
     0, or not 0 after a wrong option or if the text cannot be written.\n",
);

fn print(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    const LINE: &str = "[-Rnprs] [-u unit] [-f format] [arguments]";
    let (mut end, mut raw) = (true, false);
    let (mut format, mut to) = (None, 1);
    let mut words = &args[1..];
    // Unlike other built-ins, this one can take a word for an operand after all.
    'words: while let Some(group) = words.first().and_then(|word| word.strip_prefix(b"-")) {
        if group.is_empty() {
            break;
        }
        if group == b"-" {
            words = &words[1..];
            break;
        }
        let mut after = &words[1..];
        for (i, letter) in group.iter().enumerate() {
            match letter {
                b'n' => end = false,
                b'p' | b's' => {}
                b'r' => raw = true,
                b'R' => {
                    raw = true;
                    if i + 1 == group.len() {
                        words = after;
                        if words.first().is_some_and(|word| word == b"-n") {
                            end = false;
                            words = &words[1..];
                        }
                    }
                    break 'words;
                }
                b'f' | b'u' => {
                    let mut own = &group[i + 1..];
                    if own.is_empty() {
                        words = after;
                        let Some((next, rest)) = after.split_first() else {
                            let name = [b'-', *letter];
                            let reason = b": option requires an argument";
                            fail(shell, &[b"print: ", &name, reason]);
                            return Ok(usage(shell, "print", LINE));
                        };
                        (own, after) = (next, rest);
                    }
                    if *letter == b'f' {
                        format = Some(own);
                    } else {
                        let unit = number(own).and_then(|unit| i32::try_from(unit).ok());
                        match unit.filter(|&unit| unit >= 0) {
                            Some(unit) => to = unit,
                            None => break 'words,
                        }
                    }
                    break;
                }
                _ => {
                    fail(shell, &[b"print: -", &[*letter], b": invalid option"]);
                    return Ok(usage(shell, "print", LINE));
                }
            }
        }
        words = after;
    }
    if let Some(format) = format {
        if let [b'-', next, rest @ ..] = format {
            if *next != b'-' || !rest.is_empty() {
                fail(shell, &[b"print: -", &[*next], b": invalid option"]);
            }
            return Ok(usage(shell, "print", LINE));
        }
        let mut all = vec![format.to_vec()];
        all.extend_from_slice(words);
        return write_formatted(shell, b"print", None, &all, to);
    }
    let mut text = words.join(&b' ');
    if !raw {
        let ended;
        (text, ended) = expand_echo(shell, &with_zeros(&text));
        end &= !ended;
        // A character without a value ends the text, as in the original.
        text.truncate(text.iter().position(|&b| b == 0).unwrap_or(text.len()));
    }
    if end {
        text.push(b'\n');
    }
    write_out_to(shell, b"print", &text, to)
}

/// `echo` wants a 0 before up to three digits of an octal number. Here a 0 is one of them.
/// And here a backslash also goes before a quote or a question mark.
fn with_zeros(text: &[u8]) -> Bytes {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.iter().copied().peekable();
    while let Some(byte) = bytes.next() {
        if byte != b'\\' {
            out.push(byte);
            continue;
        }
        let next = bytes.next();
        match next {
            Some(b'\'' | b'"' | b'?') => {}
            Some(b'0'..=b'7') => out.extend(b"\\0"),
            _ => out.push(b'\\'),
        }
        out.extend(next);
    }
    out
}

pub const PRINTENV: Loadable = loadable(
    "printenv",
    printenv,
    "printenv [varname]",
    "Print the value of an exported variable, or all of them.",
    "Exit status:\n0, or not 0 if VARNAME is not exported or after an option.\n",
);

fn printenv(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (_, words) = options!(shell, args, b"", "[varname]");
    let Some(name) = words.first() else {
        let mut text = Vec::new();
        for entry in shell.environment() {
            text.extend_from_slice(entry.as_bytes());
            text.push(b'\n');
        }
        return write_out(shell, b"printenv", &text);
    };
    // An array has no value there.
    let single = shell.with_variable(name, |own| (own.export, !own.is_array()));
    match single {
        Some((true, single)) => {
            let value = shell.value(name).filter(|_| single);
            line(shell, "printenv", &value.unwrap_or_default())
        }
        _ => Ok(1),
    }
}

pub const PUSH: Loadable = loadable(
    "push",
    push,
    "push",
    "Start a copy of the shell, and wait until it ends.",
    "The copy has the variables, functions, and options of this one. If the commands\n\
     come from the keyboard, it reads the next ones, up to its exit.\n\n\
     Exit status:\n\
     That of the copy, or not 0 after an option.\n",
);

fn push(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    options!(shell, args, b"", "");
    push_shell(shell)
}
