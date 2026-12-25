//! The rules of --map-file, which rewrite the names that clients ask for. The operators
//! are those of in.tftpd(8), and runs of Debian 13's showed what the page leaves open.
use super::wire::Stop;
use bu_regex::{Captures, Options, Regex};
use std::net::IpAddr;

/// How often the rules for one request may be tried, and how long a name may become.
const LIMIT: usize = 4096;

pub(super) struct Rule {
    regex: Regex,
    replacement: Vec<u8>,
    rewrite: bool,
    /// Again while it matches: from the start, or after what was replaced.
    repeat: Option<Repeat>,
    exit: bool,
    restart: bool,
    abort: bool,
    inverted: bool,
    /// Only if a file has the name that the rule leaves, and then the name is ready.
    existing: bool,
    /// Only for downloads or uploads, and only over IPv4 or IPv6.
    get: bool,
    put: bool,
    v4: bool,
    v6: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Repeat {
    Whole,
    Rest,
}

/// The next field of a line. White space or # in one follows a backslash, which goes
/// away. Every other backslash stays, for the pattern or the replacement.
fn field(line: &mut &[u8]) -> Vec<u8> {
    let mut rest = line.trim_ascii_start();
    let mut out = Vec::new();
    while let Some((&b, tail)) = rest.split_first() {
        match (b, tail.first()) {
            (b'#', _) => {
                rest = b"";
                break;
            }
            (b'\\', Some(&next)) => {
                if next != b'#' && !next.is_ascii_whitespace() {
                    out.push(b);
                }
                out.push(next);
                rest = &tail[1..];
            }
            (b'\\', None) => rest = b"",
            (b, _) if b.is_ascii_whitespace() => break,
            _ => {
                out.push(b);
                rest = tail;
            }
        }
    }
    *line = rest;
    out
}

pub(super) fn parse(text: &[u8]) -> Result<Vec<Rule>, String> {
    let mut rules = Vec::new();
    for (n, mut line) in text.split(|b| *b == b'\n').enumerate() {
        let n = n + 1;
        let operation = field(&mut line);
        if operation.is_empty() {
            continue;
        }
        let shown = operation.escape_ascii();
        let count = |c: u8| operation.iter().filter(|b| **b == c).count();
        let has = |c: u8| count(c) > 0;
        if let Some(bad) = operation.iter().find(|b| !b"resagiGP46E~".contains(b)) {
            let bad = bad.escape_ascii();
            return Err(format!(
                "Remap command \"{shown}\" on line {n} contains invalid char \"{bad}\""
            ));
        }
        let pattern = field(&mut line);
        if pattern.is_empty() {
            return Err(format!("No regex on remap line {n}"));
        }
        let options = Options {
            extended: true,
            icase: has(b'i'),
            ..Options::default()
        };
        let regex = Regex::new_bytes(&pattern, options)
            .map_err(|e| format!("Bad regex in remap line {n}: {e}"))?;
        if has(b'r') && has(b'~') {
            return Err(format!("r rules cannot be inverted, line {n}"));
        }
        if has(b'E') && count(b'g') == 1 {
            let why = "E rules cannot be combined with g (but gg is OK)";
            return Err(format!("{why}, line {n}"));
        }
        rules.push(Rule {
            regex,
            replacement: field(&mut line),
            rewrite: has(b'r'),
            repeat: match count(b'g') {
                0 => None,
                1 => Some(Repeat::Whole),
                _ => Some(Repeat::Rest),
            },
            exit: has(b'e') || has(b'E'),
            restart: has(b's'),
            abort: has(b'a'),
            inverted: has(b'~'),
            existing: has(b'E'),
            get: has(b'G'),
            put: has(b'P'),
            v4: has(b'4'),
            v6: has(b'6'),
        });
    }
    Ok(rules)
}

/// Whose request it is.
pub(super) struct Asked {
    pub write: bool,
    pub from: IpAddr,
}

impl Rule {
    fn applies(&self, asked: &Asked) -> bool {
        !(self.get && asked.write
            || self.put && !asked.write
            || self.v4 && !asked.from.is_ipv4()
            || self.v6 && !asked.from.is_ipv6())
    }

    /// The replacement for one match, or for none where the rule wants none.
    fn text(&self, name: &[u8], groups: Option<&Captures>, from: IpAddr) -> Vec<u8> {
        let mut out = Vec::new();
        let mut case: fn(&u8) -> u8 = |b| *b;
        let mut bytes = self.replacement.iter();
        while let Some(&b) = bytes.next() {
            let number;
            let piece = match (b, if b == b'\\' { bytes.next() } else { None }) {
                (_, Some(b'U')) => {
                    case = u8::to_ascii_uppercase;
                    continue;
                }
                (_, Some(b'L')) => {
                    case = u8::to_ascii_lowercase;
                    continue;
                }
                (_, Some(b'E')) => {
                    case = |b| *b;
                    continue;
                }
                (_, Some(d @ b'0'..=b'9')) => {
                    let group = groups.and_then(|g| g.get(usize::from(d - b'0')));
                    let span = group.cloned().flatten();
                    span.map_or(&b""[..], |span| &name[span])
                }
                (_, Some(b'i')) => {
                    number = from.to_string();
                    number.as_bytes()
                }
                (_, Some(b'x')) => {
                    number = match from {
                        IpAddr::V4(a) => format!("{:08X}", u32::from(a)),
                        IpAddr::V6(a) => format!("{:032X}", u128::from(a)),
                    };
                    number.as_bytes()
                }
                (_, Some(other)) => std::slice::from_ref(other),
                (_, None) => &[b],
            };
            out.extend(piece.iter().map(case));
        }
        out
    }
}

/// The name that the rules make of one. `exists` tells whether a file has it, and `tell`
/// gets what each rule did.
pub(super) fn rename(
    rules: &[Rule],
    asked: &Asked,
    name: &[u8],
    exists: impl Fn(&[u8]) -> bool,
    tell: impl Fn(&str, &[u8]),
) -> Result<Vec<u8>, Stop> {
    let mut name = name.to_vec();
    let mut steps = 0;
    let mut at = 0;
    tell("input", &name);
    let failed = || Stop::tell(2, "Remap table failure");
    while let Some(rule) = rules.get(at) {
        let number = at;
        at += 1;
        // Where the next search starts, for a rule that goes on after what it replaced.
        let mut from = 0;
        let mut hit = false;
        let before = rule.existing.then(|| name.clone());
        loop {
            steps += 1;
            if steps > LIMIT || name.len() > LIMIT {
                tell("breaking a loop", &name);
                return Err(failed());
            }
            if !rule.applies(asked) {
                break;
            }
            let found = rule
                .regex
                .captures_at_bytes(&name, from)
                .map_err(|_| failed())?;
            if found.is_some() == rule.inverted {
                break;
            }
            let span = match found.as_ref().and_then(|groups| groups.first()) {
                Some(Some(span)) => span.clone(),
                _ => 0..name.len(),
            };
            let text = rule.text(&name, found.as_ref(), asked.from);
            let whole = [&name[..span.start], &text, &name[span.end..]].concat();
            if rule.abort {
                tell(&format!("rule {number}: abort"), &name);
                let why = if text.is_empty() {
                    b"Access denied".to_vec()
                } else {
                    whole
                };
                return Err(Stop::Tell(2, why));
            }
            if !rule.rewrite {
                hit = true;
                break;
            }
            from = if rule.repeat == Some(Repeat::Rest) {
                span.start + text.len()
            } else {
                0
            };
            hit = true;
            name = whole;
            tell(&format!("rule {number}: rewrite"), &name);
            if rule.repeat.is_none() {
                break;
            }
        }
        // Every match is replaced before the look at the files, and no file undoes it all.
        if let Some(before) = before.filter(|_| hit && !exists(&name)) {
            tell(&format!("rule {number}: no file has this name"), &name);
            (name, hit) = (before, false);
        }
        if hit && rule.exit {
            tell(&format!("rule {number}: exit"), &name);
            return Ok(name);
        }
        // The original does not start over after a rule that changes the name.
        if hit && rule.restart && !rule.rewrite && !rule.inverted {
            tell(&format!("rule {number}: restart"), &name);
            at = 0;
        }
    }
    tell("done", &name);
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What in.tftpd of tftp-hpa 5.2 with -vv made of the same names.
    #[test]
    fn names_as_the_original_makes_them() {
        let get = Asked {
            write: false,
            from: [127, 0, 0, 1].into(),
        };
        let exists = |name: &[u8]| [&b"x"[..], b"sub/y", b"c_d_e", b"c_d-e"].contains(&name);
        for (rules, name, made) in [
            (r"rg \\ /", r"\sub\y", "/sub/y"),
            (
                "r ^/tftpboot/ /\nr ^(.*)\\.txt$ \\1",
                "/tftpboot/x.txt",
                "/x",
            ),
            ("ri ^BIG$ BIG.TXT", "big", "BIG.TXT"),
            ("re ^x$ sub/y\nr ^sub/y$ none", "x", "sub/y"),
            ("rs ^zz z\nr ^zx$ x", "zzzzx", "zzzx"),
            ("rG ^get$ x\nrP ^get$ up", "get", "x"),
            ("rGP ^x$ sub/y", "x", "x"),
            ("r6 ^w$ x", "w", "w"),
            (r"r ^sp$ a\ b", "sp", "a b"),
            ("r ^esc$ c\\#d # trailing", "esc", "c#d"),
            ("r x#y sub/y", "x#y", "#y"),
            (r"r ^ip$ \i/\x", "ip", "127.0.0.1/7F000001"),
            (r"r w a\\b\n\9\z", "w", r"a\bnz"),
            (
                r"r ^(.)(.*)(.)$ q\U\1w\2\LZZ\3\Eab\iG",
                "sort",
                "qSWORzztab127.0.0.1G",
            ),
            ("rgg a aa", "aab", "aaaab"),
            ("rgg ^a b", "aaa", "baa"),
            ("rge a b\nr b c", "aa", "bb"),
            ("rE ^sub/ ", "sub/y", "sub/y"),
            ("rE ^sub/ \nr x y", "sub/x", "x"),
            ("rggE - _\nr _ -", "a-b", "a-b"),
            ("rggE - _\nr _ -", "c-d-e", "c_d_e"),
            ("E ^x$\nr ^x$ sub/y", "x", "x"),
            ("E ^z$\nr ^z$ sub/y", "z", "sub/y"),
            ("eE ^x\nr ^x$ sub/y", "x", "x"),
            ("e~ ^/\nr ^ /sub", "/x", "/sub/x"),
            ("e~ ^/\nr ^ /sub", "y", "y"),
            ("s~ ^s\nr ^ s", "y", "sy"),
            ("r c d\ng b c\ne x\nr d e", "b", "b"),
        ] {
            let table = parse(rules.as_bytes()).unwrap();
            let name = rename(&table, &get, name.as_bytes(), exists, |_, _| {});
            assert_eq!(
                name.map(|n| n.escape_ascii().to_string()).ok(),
                Some(made.as_bytes().escape_ascii().to_string()),
                "{rules}"
            );
        }
        for (rules, name, why) in [
            ("a ^p", "priv", "Access denied"),
            (r"a ^p no\ way\x", "priv", "no way7F000001riv"),
            ("rg ^ /", "b", "Remap table failure"),
            (r"rg (.*) \1\1", "b", "Remap table failure"),
            ("r ^b c\ns ^c", "b", "Remap table failure"),
        ] {
            let table = parse(rules.as_bytes()).unwrap();
            let result = rename(&table, &get, name.as_bytes(), exists, |_, _| {});
            assert!(
                matches!(result, Err(Stop::Tell(2, text)) if text == why.as_bytes()),
                "{rules}"
            );
        }
        for (rules, why) in [
            (
                "\nq ^v$ x",
                "Remap command \"q\" on line 2 contains invalid char \"q\"",
            ),
            ("r", "No regex on remap line 1"),
            ("r~ ^/ x", "r rules cannot be inverted, line 1"),
        ] {
            assert_eq!(parse(rules.as_bytes()).err().as_deref(), Some(why));
        }
    }
}
