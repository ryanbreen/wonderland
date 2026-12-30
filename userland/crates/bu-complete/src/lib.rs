//! What the words of a command can be, for the completion of a shell: which options it has, which of
//! them take a value, and of what kind the values and the operands are.
//!
//! `scripts/completions.py` makes the table from the manual pages. Nothing here runs a program, and
//! no text of a file is ever read as a command.
#![forbid(unsafe_code)]
pub mod sources;
mod table;

use std::collections::VecDeque;
pub use table::commands;
use table::{children, row, Token};

type Bytes = Vec<u8>;

/// What can stand at the cursor.
#[derive(Debug, Default, PartialEq)]
pub struct Want {
    /// Where the value starts in the word, as in `--file=`. A list with commas starts again after
    /// the last one.
    pub at: usize,
    /// Options, or words that stand for themselves, as the commands of `ip`. One that ends with `=`
    /// goes on after it.
    pub words: Vec<Bytes>,
    /// The kinds of names, the first of which counts that has any. An empty one is what a shell
    /// finds without this table. Without `Some`, there are only the words.
    pub kind: Option<&'static str>,
    /// Whether these names stand in front of the others, after a dash.
    pub dash: Option<&'static str>,
    /// Whether a name with a dash at its start would be an option here.
    pub operand: bool,
    /// The word with which another command starts. It has rules of its own.
    pub command: Option<usize>,
    /// The options so far with their values, and the operands.
    pub given: Vec<(Bytes, Bytes)>,
    pub operands: Vec<Bytes>,
}

impl Want {
    fn usual() -> Self {
        Self {
            kind: Some(""),
            ..Self::default()
        }
    }

    /// The values of options so far.
    pub fn values<'a>(&'a self, names: &'a [&str]) -> impl DoubleEndedIterator<Item = &'a Bytes> {
        let own = self.given.iter();
        let own = own.filter(|(name, _)| names.iter().any(|own| own.as_bytes() == name));
        own.map(|(_, value)| value)
    }

    fn value(mut self, word: &[u8], at: usize, kind: &'static str) -> Self {
        self.at = at;
        let colon = word[at..].iter().position(|&b| b == b':');
        let kind = match kind.strip_prefix('+') {
            // USER:GROUP.
            _ if kind == "owner" && colon.is_some() => {
                self.at += colon.map_or(0, |colon| colon + 1);
                "group"
            }
            Some(kind) => {
                let comma = word[at..].iter().rposition(|&b| b == b',');
                self.at += comma.map_or(0, |comma| comma + 1);
                kind
            }
            None => kind,
        };
        self.kind = Some(kind);
        self
    }
}

/// Whether the table has a command.
pub fn knows(name: &[u8]) -> bool {
    row(name).is_some()
}

/// The words of a kind that has a list of its own, as `always,auto,never`.
pub fn list_of(kind: &str) -> Option<impl Iterator<Item = &str>> {
    let list = if kind.contains(',') {
        Some(kind)
    } else {
        row(format!("@{kind}").as_bytes()).map(|row| row.operands)
    };
    list.map(|list| list.split(',').filter(|word| !word.is_empty()))
}

/// Whether a word sets a variable for the command after it.
fn is_assignment(word: &[u8]) -> bool {
    let name = word.split(|&b| b == b'=').next().unwrap_or_default();
    let is_name = |b: &u8| b.is_ascii_alphanumeric() || *b == b'_';
    word.len() > name.len() && !name.is_empty() && name.iter().all(is_name)
}

/// The rules of a command and of the commands of it that the line names.
struct Rules {
    name: Bytes,
    operands: &'static str,
    /// The options, those of the inner command first.
    options: Vec<&'static str>,
    after: &'static str,
    /// How many operands there were.
    count: usize,
}

impl Rules {
    fn new(name: &[u8]) -> Option<Self> {
        let row = row(name)?;
        Some(Self {
            name: name.to_vec(),
            operands: row.operands,
            options: vec![row.options],
            after: row.after,
            count: 0,
        })
    }

    fn tokens(&self) -> impl Iterator<Item = Token> + '_ {
        let lists = self.options.iter();
        lists.flat_map(|options| {
            options
                .split(' ')
                .filter(|token| !token.is_empty())
                .map(Token::new)
        })
    }

    fn find(&self, name: &[u8]) -> Option<Token> {
        self.tokens().find(|token| token.name.as_bytes() == name)
    }

    /// Go into the command that a word names. `ip a` is `ip address`.
    fn enter(&mut self, word: &[u8]) -> bool {
        let start = [&self.name[..], b" "].concat();
        let names = || children(&start).map(|name| name.as_bytes());
        let short = || names().find(|name| !word.is_empty() && name.starts_with(word));
        let found = names().find(|name| *name == word).or_else(short);
        let Some(row) = found.and_then(|name| {
            self.name = [&start[..], name].concat();
            row(&self.name)
        }) else {
            return false;
        };
        self.operands = row.operands;
        self.options.insert(0, row.options);
        self.after = row.after;
        self.count = 0;
        true
    }

    /// Note an option of the line. After some, the operands are of other kinds: `grep -e` has its
    /// pattern already.
    fn note(&mut self, want: &mut Want, name: &str, value: Bytes) {
        for group in self.after.split(';') {
            if let Some((options, kinds)) = group.split_once('>') {
                if options.split(',').any(|option| option == name) {
                    self.operands = kinds;
                }
            }
        }
        want.given.push((name.into(), value));
    }

    /// The kind of the next operand.
    fn operand(&self) -> &'static str {
        let mut kinds = self.operands.split(' ');
        let last = kinds.clone().next_back().unwrap_or_default();
        kinds.nth(self.count).unwrap_or(last)
    }

    /// The values that the letters of a word take, as in `-xf`, and the letters. The last value can
    /// be there already.
    fn letters(&self, word: &[u8]) -> Option<Vec<(Token, Option<usize>)>> {
        let mut found = Vec::new();
        for (at, &b) in word.iter().enumerate() {
            let token = self.find(&[b'-', b])?;
            let attached = (token.mark != 0 && at + 1 < word.len()).then_some(at + 1);
            found.push((token, attached));
            if attached.is_some() {
                break;
            }
        }
        Some(found)
    }
}

/// Find what the word at the cursor can be. `words` are those between the name of the command and
/// this one, and none of them has quotes. A command that the table does not have gets nothing.
pub fn want(name: &[u8], words: &[Bytes], word: &[u8]) -> Option<Want> {
    let mut rules = Rules::new(name)?;
    let mut want = Want::default();
    // The kinds of the values that still have to come.
    let mut values: VecDeque<(&'static str, &'static str)> = VecDeque::new();
    let mut ended = false;
    let old_tar = name == b"tar";
    for (at, own) in words.iter().enumerate() {
        if let Some((option, _)) = values.pop_front() {
            rules.note(&mut want, option, own.clone());
            continue;
        }
        if !ended && own == b"--" {
            ended = true;
            continue;
        }
        let sign = own.first().is_some_and(|b| b"-+".contains(b)) && own.len() > 1;
        if old_tar && at == 0 && !sign {
            // Each letter takes its value from a word of its own.
            for &b in own {
                match rules.find(&[b'-', b]) {
                    Some(token) if token.mark == b':' => values.push_back((token.name, token.kind)),
                    Some(token) => rules.note(&mut want, token.name, Bytes::new()),
                    None => {}
                }
            }
            continue;
        }
        if !ended || !sign {
            let equals = own.iter().position(|&b| b == b'=');
            if let Some(token) = rules.find(own) {
                match token.mark {
                    b':' | b'=' => values.push_back((token.name, token.kind)),
                    _ => rules.note(&mut want, token.name, Bytes::new()),
                }
                continue;
            }
            let named = equals.and_then(|at| Some((rules.find(&own[..at])?, at + 1)));
            if let Some((token, at)) = named {
                rules.note(&mut want, token.name, own[at..].into());
                continue;
            }
        }
        if !ended && sign {
            let letters = rules.letters(&own[1..]).filter(|_| !own.starts_with(b"--"));
            for (token, attached) in letters.unwrap_or_default() {
                match attached {
                    None if token.mark == b':' => values.push_back((token.name, token.kind)),
                    _ => {
                        let value = attached.map_or(Bytes::new(), |at| own[at + 1..].into());
                        rules.note(&mut want, token.name, value);
                    }
                }
            }
            continue;
        }
        if rules.count == 0 && rules.enter(own) {
            continue;
        }
        if rules.operand() == "command" {
            if is_assignment(own) {
                continue;
            }
            want.command = Some(at);
            return Some(want);
        }
        rules.count += 1;
        want.operands.push(own.clone());
    }
    if let Some((_, kind)) = values.pop_front() {
        return Some(want.value(word, 0, kind));
    }
    let equals = word.iter().position(|&b| b == b'=');
    if let Some(at) = equals.filter(|_| !ended) {
        if let Some(token) = rules.find(&word[..at]) {
            return Some(want.value(word, at + 1, token.kind));
        }
    }
    let sign = word.first().filter(|b| b"-+".contains(b));
    if let Some(sign) = sign.filter(|_| !ended) {
        let mut names: Vec<Bytes> = Vec::new();
        for token in rules
            .tokens()
            .filter(|token| token.name.as_bytes()[0] == *sign)
        {
            if token.name == "-" {
                want.dash = Some(token.kind);
            } else if token.name != "-?" {
                // The shell would read that one as a pattern.
                let equals = if token.mark == b'=' { "=" } else { "" };
                names.push([token.name, equals].concat().into());
            }
        }
        let starts = names.iter().any(|name| name.starts_with(word));
        if !starts && want.dash.is_none() && !word.starts_with(b"--") {
            let last = rules
                .letters(&word[1..])
                .and_then(|mut letters| letters.pop());
            if let Some((token, Some(at))) = last {
                return Some(want.value(word, at + 1, token.kind));
            }
        }
        if equals.is_some() && !starts {
            // An option that the table does not have.
            return Some(Want::usual());
        }
        if *sign == b'-' || starts {
            want.words = names;
            return Some(want);
        }
    }
    if old_tar && words.is_empty() && !word.is_empty() {
        // The letters without a dash. One of the first says what to do.
        let used = |letter: &u8| word.contains(letter);
        let acts = word.iter().any(|b| b"Acdrtux".contains(b));
        let letters = rules
            .tokens()
            .filter_map(|token| match token.name.as_bytes() {
                [b'-', b] if b.is_ascii_alphabetic() => Some(*b),
                _ => None,
            });
        let letters = letters.filter(|b| !used(b) && !(acts && b"Acdrtux".contains(b)));
        if word.iter().all(|b| rules.find(&[b'-', *b]).is_some()) {
            want.words = letters.map(|b| [word, &[b]].concat()).collect();
            return Some(want);
        }
    }
    for token in rules
        .tokens()
        .filter(|token| !token.name.starts_with(['-', '+']))
    {
        let equals = if token.mark == b'=' { "=" } else { "" };
        want.words.push([token.name, equals].concat().into());
    }
    if rules.count == 0 {
        let start = [&rules.name[..], b" "].concat();
        want.words
            .extend(children(&start).map(|name| name.as_bytes().to_vec()));
        if old_tar && words.is_empty() {
            want.words = [b"A", b"c", b"d", b"r", b"t", b"u", b"x"]
                .map(|b| b.to_vec())
                .into();
        }
    }
    want.operand = !ended;
    let kind = rules.operand();
    Some(want.value(word, 0, kind))
}

#[cfg(test)]
mod tests {
    use super::{knows, list_of, want, Want};

    /// What the last word of a line can be.
    fn ask(line: &str) -> Want {
        let mut words = line.split(' ').map(|word| word.as_bytes().to_vec());
        let name = words.next().unwrap_or_default();
        let mut words: Vec<_> = words.collect();
        let word = words.pop().unwrap_or_default();
        want(&name, &words, &word).unwrap_or_default()
    }

    #[test]
    fn a_value_has_its_kind_and_its_place() {
        let cases = [
            ("chown ro", 0, "owner"),
            ("chown root:w", 5, "group"),
            ("chown root f", 0, "file"),
            ("chown -R root f", 0, "file"),
            ("tar -xf a", 0, "archive"),
            ("tar xf a", 0, "archive"),
            ("tar xfC a.tar b", 0, "dir"),
            ("tar -xfa", 3, "archive"),
            ("tar tf a.tar b", 0, "member"),
            ("tar --file=a", 7, "archive"),
            ("tar -f a -C b", 0, "dir"),
            ("dd if=a", 3, "file"),
            ("dd conv=ascii,sy", 11, "encoding"),
            ("usermod -G a,b", 2, "group"),
            ("usermod --groups=a,b", 11, "group"),
            ("find . -user r", 0, "user"),
            ("find . -exec l", 0, "command"),
            ("kill -s H", 0, "signal"),
            ("kill -s HUP 1", 0, "pid|job"),
            ("kill -HUP 1", 0, "pid|job"),
            ("sudo -u r", 0, "user"),
            ("sudo -u root l", 0, "command"),
            ("sudo A=1 l", 0, "command"),
            ("timeout 5 l", 0, "command"),
            ("ls -- -a", 0, ""),
            ("cd -- -a", 0, "cdpath"),
            ("ip link set dev e", 0, "interface"),
            ("ip l s e", 0, "interface"),
            ("systemctl start s", 0, "unit"),
            ("systemctl --now enable s", 0, "unitfile"),
            ("ls --nothing=a", 0, ""),
            // The first operand is another one after some options.
            ("grep a", 0, "-"),
            ("grep x a", 0, "file"),
            ("grep -e x a", 0, "file"),
            ("grep -ie x a", 0, "file"),
            ("grep --regexp=x a", 0, "file"),
            ("grep -f x a", 0, "file"),
            ("zgrep -e x a", 0, "file"),
            ("sed s/a/b/ a", 0, "file"),
            ("sed -e a", 0, "-"),
            ("sed -n -e s/a/b/ a", 0, "file"),
            ("sed --expression=p a", 0, "file"),
            ("awk -f x a", 0, "file"),
            ("gawk -v a=1 -f x a", 0, "file"),
            ("jq -f x", 0, "file"),
            ("sudo -e a", 0, "file"),
            ("sudo -u root -e a", 0, "file"),
            ("sudo -l a", 0, "command"),
            ("runuser a", 0, "user"),
            ("runuser -u root a", 0, "command"),
            ("chown --reference=x a", 0, "file"),
            ("chmod --reference x a", 0, "file"),
            ("taskset -p a", 0, "pid"),
            ("chrt 5 a", 0, "command"),
            ("renice 5 a", 0, "pid"),
            ("renice -n 5 -u a", 0, "user"),
            ("bash -c a", 0, "program|file"),
            ("unset -f a", 0, "function"),
            ("unset -f a b", 0, "function"),
            ("trap -p E", 0, "signal"),
            ("shopt -so a", 0, "setopt"),
            ("mount --bind a", 0, "dir"),
            ("nc -U a", 0, "file"),
        ];
        for (line, at, kind) in cases {
            let want = ask(line);
            assert_eq!((want.at, want.kind), (at, Some(kind)), "{line}");
        }
    }

    #[test]
    fn words_stand_for_themselves() {
        let has = |line: &str, word: &str| ask(line).words.contains(&word.as_bytes().to_vec());
        for (line, word) in [
            ("ls -", "-a"),
            ("ls --co", "--color"),
            ("sort --f", "--field-separator="),
            ("ip ", "address"),
            ("ip a ", "show"),
            ("systemctl ", "restart"),
            ("svc ", "restart"),
            ("tmux ", "attach-session"),
            ("tar x", "xf"),
            ("tar ", "x"),
            ("dd ", "if="),
        ] {
            assert!(has(line, word), "{line} {word}");
        }
        for (line, word) in [
            ("ls -- -", "-a"),
            ("tar xf", "xft"),
            ("svc restart ", "restart"),
        ] {
            assert!(!has(line, word), "{line} {word}");
        }
        assert_eq!(ask("kill -").dash, Some("signal"));
        assert!(ask("ls ").operand && !ask("ls -- ").operand);
    }

    #[test]
    fn a_command_can_run_another() {
        for (line, at) in [
            ("sudo ls -", 0),
            ("sudo -u root ls -", 2),
            ("env A=1 B=2 ls -", 2),
            ("nice -n 5 ls -", 2),
            ("timeout -s HUP 5 ls -", 3),
            ("xargs -0 rm -", 1),
        ] {
            assert_eq!(ask(line).command, Some(at), "{line}");
        }
    }

    #[test]
    fn no_word_is_too_odd() {
        let words: [&[u8]; 15] = [
            b"",
            b"-",
            b"--",
            b"+",
            b"=",
            b":",
            b",",
            b"@",
            b"-=",
            b"a=",
            b"[",
            b"\xff",
            b"-\xc3",
            b"--\xff=\xfe",
            b"\n",
        ];
        for command in super::commands() {
            let mut own = command.split(' ').map(|word| word.as_bytes().to_vec());
            let name = own.next().unwrap_or_default();
            let own: Vec<_> = own.collect();
            for first in [&b""[..], b"-", b"-\xff"] {
                for last in words {
                    let before = [&own[..], &[first.to_vec()]].concat();
                    for before in [&own[..], &before[..]] {
                        let want = want(&name, before, last).unwrap_or_default();
                        assert!(want.at <= last.len(), "{command} {first:?} {last:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn what_came_before_is_known() {
        let want = ask("tar -xf a.tar --directory=/x b");
        let of = |names: &[&str]| want.values(names).next_back().cloned();
        assert_eq!(of(&["-f", "--file"]), Some(b"a.tar".to_vec()));
        assert_eq!(of(&["-C", "--directory"]), Some(b"/x".to_vec()));
        assert_eq!(of(&["-x"]), Some(b"".to_vec()));
        let words: Vec<_> = list_of("always,auto,never").into_iter().flatten().collect();
        assert_eq!(words, ["always", "auto", "never"]);
        assert!(list_of("sshoption").is_some_and(|mut list| list.any(|word| word == "Port=")));
        assert!(list_of("file").is_none() && !knows(b"no-such-command") && !knows(b"ip a"));
    }
}
