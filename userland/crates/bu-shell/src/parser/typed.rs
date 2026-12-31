//! Whether a word that somebody is typing can be the name of a command. The parser reads all
//! that comes before it, on this line and on those that it goes on with, and a word at the end.
//! Then it only has to say whether it took that word for the first one of a simple command.
use super::*;

/// The word at the end, which no alias, keyword, or assignment can be.
const WORD: &[u8] = b"\"\"";

impl Parser<'_> {
    /// Whether a command can start at the end of this text, which can leave much open.
    pub fn starts_command(text: &[u8], host: &mut dyn Host) -> bool {
        let mut input = Input::fragment([text, WORD].concat(), 1);
        let mut parser = Parser::new(&mut input, host);
        parser.typed = Some(false);
        while let Ok(Some(_)) = parser.complete_command() {}
        parser.typed == Some(true)
    }

    /// Say that a simple command can have its name here.
    #[inline]
    pub(super) fn name_comes(&mut self) {
        if self.typed.is_some() && self.input.left() == WORD.len() {
            self.typed = Some(true);
        }
    }

    /// The same for the commands of a backquote without its end.
    pub(super) fn read_typed(&mut self, text: &[u8]) {
        if let (Some(_), Some(text)) = (self.typed, text.strip_suffix(WORD)) {
            self.typed = Some(Self::starts_command(text, self.host));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Parser;
    use crate::{shell::Shell, Program};

    static BASH: Program = Program {
        name: "bash",
        version: "",
        help: "",
        bash: true,
        dash: false,
        loadables: &[],
    };

    /// What comes before a word, and whether a command can start there. Each text is one line,
    /// and a line that a backslash and a newline go on with in place of its last blank.
    #[test]
    fn the_parser_says_where_a_command_can_start() {
        let cases = [
            ("", true),
            ("ls ", false),
            ("ls A=1 ", false),
            // Assignments.
            ("A=1 B='2 3' ", true),
            ("A=1 ls ", false),
            ("DIR=$(pwd) ", true),
            ("A=\"$(pwd; ls)\" B=(1 2) ", true),
            ("A=`pwd` B=${x:-a b} C=$((1+2)) ", true),
            ("A+=1 a[1]=2 ", true),
            ("LC_ALL=C \"$(command -v sort)\" ", false),
            ("A=1 $(pwd) ", false),
            ("$(A=1) ", false),
            ("ls $(A=1) ", false),
            ("A=", false),
            ("x=(", false),
            ("x=(a ", false),
            // Redirections.
            ("> ", false),
            ("2> ", false),
            ("{fd}> ", false),
            ("&> ", false),
            (">& ", false),
            ("<<< ", false),
            (">a ", true),
            ("2>a ", true),
            ("{fd}>a ", true),
            ("&>a ", true),
            ("2>&1 ", true),
            ("<<<a ", true),
            (">a A=1 2>\"b\"c >&2 ", true),
            ("ls 2>&1 ", false),
            ("ls 2> ", false),
            // Operators and reserved words.
            ("ls; ", true),
            ("ls | ", true),
            ("ls |& ", true),
            ("ls && ", true),
            ("ls || ", true),
            ("ls & ", true),
            ("! ", true),
            ("time ", true),
            ("time -p ", true),
            ("! A=1 ", true),
            ("if ", true),
            ("if ls; then ", true),
            ("if ls; then ls ", false),
            ("if ls; then ls; else ", true),
            ("while ls; do ", true),
            ("for i in a; do ", true),
            ("for i in ", false),
            ("for ", false),
            ("case ", false),
            ("case a in a) ", true),
            ("{ ", true),
            ("( ", true),
            ("ls; { ls; } ", false),
            ("f() { ", true),
            ("echo do ", false),
            ("[[ ", false),
            ("[[ a && ", false),
            ("[[ a ]] && ", true),
            // Substitutions, and what they are in.
            ("ls $( ", true),
            ("ls $(ls; ", true),
            ("ls $(ls ", false),
            ("ls $(ls) ", false),
            ("ls \"a $( ", true),
            ("ls \"a $(ls | ", true),
            ("ls \"${x:-$( ", true),
            ("ls ` ", true),
            ("ls `ls; ", true),
            ("ls `ls ", false),
            ("ls `A=1` ", false),
            ("ls <( ", true),
            ("ls <(ls) ", false),
            // Text.
            ("ls \"a; ", false),
            ("ls 'a; ", false),
            ("ls ${x:- ", false),
        ];
        let mut shell = Shell::new(&BASH, b"bash".to_vec(), Vec::new());
        for (text, command) in cases {
            let found = Parser::starts_command(text.as_bytes(), &mut shell);
            assert_eq!(found, command, "{text:?}");
            let Some(start) = text.strip_suffix(' ') else {
                continue;
            };
            let joined = format!("{start} \\\n");
            let found = Parser::starts_command(joined.as_bytes(), &mut shell);
            assert_eq!(found, command, "{joined:?}");
        }
    }

    /// Lines that end without a backslash.
    #[test]
    fn a_command_can_start_some_lines() {
        let cases = [
            ("if true\n", true),
            ("if\n", true),
            ("case a in\na)\n", true),
            ("f() {\n", true),
            ("true &&\n", true),
            ("echo \"$(\n", true),
            ("echo \"a\n", false),
            ("ls # ; ", false),
            ("ls # \\\n", true),
            ("x=(\n", false),
            ("[[ a &&\n", false),
            ("{ cat <<E\n", false),
            ("{ cat <<E\n$(", true),
            ("{ cat <<'E'\n$(", false),
            ("{ cat <<E\nE\n", true),
        ];
        let mut shell = Shell::new(&BASH, b"bash".to_vec(), Vec::new());
        for (text, starts) in cases {
            let found = Parser::starts_command(text.as_bytes(), &mut shell);
            assert_eq!(found, starts, "{text:?}");
        }
    }
}
