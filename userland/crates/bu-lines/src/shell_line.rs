//! Lines for a shell in which %, #, <cword>, and their relatives stand for names: Vim's reference
//! manual, :_%.
//!
//! On purpose: a name is one word of text there, whatever is in it. The shell gets the names as
//! variables, so that no byte of one is ever a part of what it reads. Each is a piece of its own,
//! "$EX_NAME1", which means the same in a Bourne shell, csh, and fish: quotes that are open are
//! closed before it, and opened again after it. What people see has the name as it is, or with
//! what the shell needs around it.
use super::{names::quoted_for_shell, Editor, Result};

/// Who takes the line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Taker {
    /// The shell, for a command in which ! stands for the last one.
    Escape,
    Shell,
    /// The editor itself: only double quotes and backslashes keep a word together.
    Words,
}
pub(crate) struct ShellLine {
    /// What runs, with variables for the names.
    pub script: Vec<u8>,
    pub names: Vec<Vec<u8>>,
    /// The line with the names in it.
    pub shown: Vec<u8>,
}
/// The variables of the names, for the environment of the shell.
pub(crate) fn variables(names: &[Vec<u8>]) -> impl Iterator<Item = (String, &[u8])> {
    let all = names.iter().enumerate();
    all.map(|(at, name)| (format!("EX_NAME{}", at + 1), &name[..]))
}

/// A name for a place in a line, which is outside of quotes, or in some.
fn escaped(name: &[u8], quote: u8, taker: Taker) -> Vec<u8> {
    let plain = |b: &u8| b.is_ascii_alphanumeric() || b"%+,-./:@_".contains(b) || *b >= 128;
    let mut made = Vec::new();
    for b in name {
        match quote {
            b'\'' if *b == b'\'' => made.extend(br"'\''"),
            b'\'' => made.push(*b),
            b'"' if !br#""\$`"#.contains(b) => made.push(*b),
            // A backslash before it would take the line break away.
            0 if *b == b'\n' && taker != Taker::Words => made.extend(b"'\n'"),
            0 if plain(b) => made.push(*b),
            _ => made.extend([b'\\', *b]),
        }
    }
    if name.is_empty() && quote == 0 && taker != Taker::Words {
        made.extend(b"''");
    }
    made
}

/// Where a line is: in the quotes of a part, which $( and ` begin and end.
struct Place {
    /// What ends each part, and the quote that is open there. The first one has no end.
    parts: Vec<(u8, u8)>,
    taker: Taker,
}
impl Place {
    fn quote(&self) -> u8 {
        self.parts.last().map_or(0, |part| part.1)
    }
    /// Go on after a character without a backslash, and with what comes before it, unless that
    /// had one.
    fn pass(&mut self, b: u8, before: Option<u8>) {
        let words = self.taker == Taker::Words;
        let Some((end, quote)) = self.parts.last_mut() else {
            return;
        };
        match (b, *quote) {
            (b'\'', _) if words => {}
            (b'"' | b'\'', _) if *quote == b => *quote = 0,
            (b'"' | b'\'', 0) => *quote = b,
            (_, b'\'') => {}
            _ if words => {}
            (b')' | b'`', 0) if *end == b => drop(self.parts.pop()),
            (b'`', _) => self.parts.push((b, 0)),
            // One that begins in quotes has quotes of its own.
            (b'(', quote) if before == Some(b'$') || quote == 0 => self.parts.push((b')', 0)),
            _ => {}
        }
    }
}

impl Editor {
    /// Put the names into a line. Where ! stands for the last command, that has the names that
    /// it had when it ran.
    pub(crate) fn shell_line(&mut self, line: &[u8], taker: Taker) -> Result<ShellLine> {
        let again = taker == Taker::Escape;
        let mut names = match again && line.contains(&b'!') {
            true => self.last_names.clone(),
            false => Vec::new(),
        };
        let (mut script, mut shown) = (Vec::new(), Vec::new());
        let mut place = Place {
            parts: vec![(0, 0)],
            taker,
        };
        let signs: &[u8] = if again { b"%#!" } else { b"%#<" };
        let mut escapes = false;
        let mut last = None;
        let mut rest = line;
        while let Some((&b, tail)) = rest.split_first() {
            let before = last.take();
            rest = tail;
            let escaped_one = std::mem::take(&mut escapes);
            if b == b'\\' {
                // Measured: this is so after another backslash too.
                let sign = rest.split_first().filter(|(b, tail)| {
                    signs.contains(b) && (**b != b'<' || Self::is_special(tail))
                });
                if let Some((_, tail)) = sign {
                    rest = tail;
                } else {
                    escapes = !escaped_one && place.quote() != b'\'';
                }
                let b = sign.map_or(b, |(sign, _)| *sign);
                script.push(b);
                shown.push(b);
                continue;
            }
            if b == b'!' && again {
                if self.last_shell.is_empty() {
                    return Err("No previous command");
                }
                script.extend_from_slice(&self.last_shell);
                shown.extend_from_slice(&self.last_shell);
                continue;
            }
            if !(b == b'%' || b == b'#' || b == b'<' && Self::is_special(rest)) {
                if !escaped_one {
                    place.pass(b, before);
                    last = Some(b);
                }
                script.push(b);
                shown.push(b);
                continue;
            }
            let (new, quoted) = match self.listed_names(b, &mut rest)? {
                Some(listed) => (listed.to_vec(), false),
                None => {
                    let (name, quoted) = self.changed_name(b, &mut rest)?;
                    (vec![name], quoted)
                }
            };
            let quote = place.quote();
            let around = [quote].into_iter().filter(|quote| *quote != 0);
            for (at, name) in new.into_iter().enumerate() {
                if at > 0 {
                    script.push(b' ');
                    shown.push(b' ');
                }
                // The shell gets a name as one word anyway, except between double quotes, where
                // the quotes of :S are text.
                let name = match quoted && quote == b'"' {
                    true => quoted_for_shell(&name),
                    false => name,
                };
                shown.extend(match quoted && quote == 0 {
                    true => quoted_for_shell(&name),
                    false => escaped(&name, quote, taker),
                });
                names.push(name);
                script.extend(around.clone());
                script.extend_from_slice(format!("\"$EX_NAME{}\"", names.len()).as_bytes());
                script.extend(around.clone());
            }
        }
        Ok(ShellLine {
            script,
            names,
            shown,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Options;
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::Path, process::Command};

    /// What a shell prints for a line, with a name for %, and what people see of it.
    fn said_by(shell: &str, name: &str, line: &str, taker: Taker) -> (String, String) {
        let mut e = Editor::new(Options {
            ex: true,
            ..Default::default()
        });
        e.name = name.into();
        let made = e.shell_line(line.as_bytes(), taker).unwrap();
        let run = |script: &[u8]| {
            let mut shell = Command::new(shell);
            shell.arg("-c").arg(OsStr::from_bytes(script));
            for (variable, name) in variables(&made.names) {
                shell.env(variable, OsStr::from_bytes(name));
            }
            String::from_utf8(shell.output().unwrap().stdout).unwrap()
        };
        (run(&made.script), String::from_utf8(made.shown).unwrap())
    }
    fn said(name: &str, line: &str, taker: Taker) -> (String, String) {
        said_by("/bin/sh", name, line, taker)
    }
    /// Those that this system has.
    fn shells(all: &'static [&str]) -> impl Iterator<Item = &'static str> {
        all.iter()
            .copied()
            .filter(|shell| Path::new(shell).exists())
    }
    const BOURNE: &[&str] = &["/bin/sh", "/bin/bash", "/bin/dash"];
    const OTHERS: &[&str] = &["/bin/csh", "/usr/bin/fish"];
    const NAMES: [&str; 15] = [
        "a b",
        "a;echo x",
        "$(echo x)",
        "`echo x`",
        "it's",
        "q\"r",
        r"a\b",
        "a\nb",
        "*",
        "~",
        "a=b",
        "-n",
        "a|b>c&",
        "#!",
        "é ß",
    ];

    #[test]
    fn a_name_means_the_same_to_every_shell() {
        for shell in shells(BOURNE).chain(shells(OTHERS)) {
            for name in NAMES {
                // csh ends a word in double quotes at a line break.
                if shell == "/bin/csh" && name.contains('\n') {
                    continue;
                }
                for (line, is) in [
                    ("printf '[\\%s]' %", "[@]"),
                    ("printf '[\\%s]' \"%\" '%' %:S", "[@][@][@]"),
                    (
                        "printf '[\\%s]' x%y \"x % y\" 'x % y'",
                        "[x@y][x @ y][x @ y]",
                    ),
                ] {
                    let (said, _) = said_by(shell, name, line, Taker::Shell);
                    assert_eq!(said, is.replace('@', name), "{shell}: {line}");
                }
            }
        }
    }

    #[test]
    fn what_a_backslash_escaped_starts_nothing() {
        for shell in shells(BOURNE) {
            for (line, is) in [
                (r#"printf '[\%s]' "\$(%""#, "[$(a b]"),
                (r#"printf '[\%s]' "s/\$(/X/" %"#, "[s/$(/X/][a b]"),
                (
                    r#"printf '[\%s]' '\<word\>' '\<cword>' %"#,
                    r"[\<word\>][<cword>][a b]",
                ),
            ] {
                let (said, _) = said_by(shell, "a b", line, Taker::Shell);
                assert_eq!(said, is, "{shell}: {line}");
            }
        }
    }

    #[test]
    fn a_name_is_one_word_of_text_wherever_it_stands() {
        for name in NAMES {
            for line in [
                "printf '[\\%s]' %",
                "printf '[\\%s]' \"%\"",
                "printf '[\\%s]' '%'",
                "printf '[\\%s]' %:S",
                "printf '[\\%s]' \"$(printf '\\%s' \"%\")\"",
                "printf '[\\%s]' \"$(printf '\\%s' %)\"",
                "printf '[\\%s]' \"`printf '\\%s' '%'`\"",
                "(printf '[\\%s]' \"$(printf '\\%s' '%')\")",
            ] {
                for taker in [Taker::Shell, Taker::Escape] {
                    let (said, _) = said(name, line, taker);
                    assert_eq!(said, format!("[{name}]"), "{line}");
                }
            }
        }
    }

    #[test]
    fn people_see_a_name_with_what_the_shell_needs() {
        for (name, line, shown) in [
            ("a.c", "cc % \"%\" '%'", "cc a.c \"a.c\" 'a.c'"),
            ("a b", "cc % \"%\" '%'", r#"cc a\ b "a b" 'a b'"#),
            ("a$b'", "cc % \"%\" '%'", r#"cc a\$b\' "a\$b'" 'a$b'\'''"#),
            ("a b", "cc %:S \"%:S\" \\%", r#"cc 'a b' "'a b'" %"#),
        ] {
            assert_eq!(said(name, line, Taker::Shell).1, shown);
        }
        let name = "a \"b\nc\\";
        let words = said(name, "x % \"%\" '%'", Taker::Words).1;
        let words = crate::jobs::words_of(words.as_bytes());
        let quoted = format!("'{name}'");
        assert_eq!(words, ["x", name, name, &quoted].map(str::as_bytes));
    }
}
