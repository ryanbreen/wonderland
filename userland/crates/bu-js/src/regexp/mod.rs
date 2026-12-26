//! Regular expressions (section 22.2): a pattern becomes a tree, that becomes a small program,
//! and a machine runs it with a stack of choices that it can go back to.
mod parse;
mod run;
mod set;

pub use parse::{Flags, MEMORY};
pub use run::Stop;
pub use set::CharSet;

use crate::string::JsStr;
use parse::{Node, Tree};
use std::rc::Rc;

/// What one character has to be.
#[derive(Clone, Debug)]
enum Test {
    Char(u32),
    Two(u32, u32),
    Set(Rc<CharSet>),
}
impl Test {
    #[inline(always)]
    fn has(&self, c: u32) -> bool {
        match self {
            Test::Char(x) => *x == c,
            Test::Two(x, y) => *x == c || *y == c,
            Test::Set(set) => set.has(c),
        }
    }
}
#[derive(Clone, Debug)]
enum Inst {
    /// One character, ahead or behind.
    One(Test, bool),
    /// Units one after the other, ahead.
    Text(Rc<[u16]>),
    /// The same test again and again.
    Many {
        test: Test,
        min: u32,
        max: u32,
        greedy: bool,
        back: bool,
    },
    Start(bool),
    End(bool),
    Word(bool, Rc<CharSet>),
    /// Remember the place in a register.
    Mark(u32),
    /// A group ends, which began at the place in the register.
    Close {
        mark: u32,
        group: u32,
        back: bool,
    },
    /// Forget groups.
    Clear(u32, u32),
    /// Go on, and come back to the other place if that fails.
    Fork(u32),
    /// The other way round.
    ForkTo(u32),
    Jump(u32),
    /// A register gets 0.
    Zero(u32),
    /// The head of a loop with a counter: whether to go into it, which is the next
    /// instruction, or past it.
    Loop {
        count: u32,
        min: u32,
        max: u32,
        greedy: bool,
        exit: u32,
    },
    /// The end of the loop: one more turn is done, which began at the place in `mark`, and
    /// must not have been empty if it was more than those that have to be.
    Again {
        count: u32,
        mark: u32,
        min: u32,
        head: u32,
    },
    Same {
        groups: Rc<[u32]>,
        ignore_case: bool,
        back: bool,
    },
    /// What follows up to `Done` has to match here, or must not.
    Look {
        negative: bool,
        end: u32,
    },
    Done,
}

pub struct Program {
    code: Vec<Inst>,
    pub flags: Flags,
    /// The name of each group.
    pub names: Vec<Option<JsStr>>,
    registers: usize,
    /// What a match can begin with, if that is known.
    first: Option<CharSet>,
    /// Whether it can only be at the start of the text.
    anchored: bool,
    bytes: usize,
}

/// Whether a pattern is one, and fits into so many bytes.
pub fn check(source: &JsStr, flags: &JsStr, room: usize) -> Result<(), &'static str> {
    parse::parse(source, flags, room).map(|_| ())
}

struct Compiler {
    code: Vec<Inst>,
    registers: u32,
    unicode: bool,
}
/// Instructions of one program, which patterns with loops of loops could pass.
const MOST: usize = 1 << 22;

impl Program {
    /// The error is `MEMORY` if it needs more bytes than `room`.
    pub fn new(source: &JsStr, flags: &JsStr, room: usize) -> Result<Self, &'static str> {
        let Tree { node, flags, names } = parse::parse(source, flags, room)?;
        let mut c = Compiler {
            code: vec![],
            registers: names.len() as u32 * 2,
            unicode: flags.unicode,
        };
        c.node(&node, false)?;
        c.code.push(Inst::Done);
        let mut first = CharSet::default();
        let known = !begin(&node, &mut first);
        let bytes = 256
            + c.code.iter().map(Inst::bytes).sum::<usize>()
            + names.len() * size_of::<Option<JsStr>>();
        Ok(Self {
            bytes,
            code: c.code,
            flags,
            names: names.into_iter().map(|n| n.map(JsStr::from)).collect(),
            registers: c.registers as usize,
            first: known.then_some(first),
            anchored: matches!(&node, Node::Start(false))
                || matches!(&node, Node::Seq(all) if matches!(all[0], Node::Start(false))),
        })
    }
    pub fn has_names(&self) -> bool {
        self.names.iter().any(Option::is_some)
    }
    /// The bytes that it takes.
    pub fn weight(&self) -> usize {
        self.bytes
    }
}
impl Inst {
    fn bytes(&self) -> usize {
        size_of::<Self>()
            + match self {
                Inst::One(Test::Set(set), _)
                | Inst::Many {
                    test: Test::Set(set),
                    ..
                }
                | Inst::Word(_, set) => set.bytes(),
                Inst::Text(units) => 16 + units.len() * 2,
                Inst::Same { groups, .. } => 16 + groups.len() * 4,
                _ => 0,
            }
    }
}

/// Add the characters that a match can begin with. The result is whether it can be empty, so
/// that they are not all.
fn begin(node: &Node, out: &mut CharSet) -> bool {
    match node {
        Node::Char(c) => {
            *out = out.or(&CharSet::one(*c));
            false
        }
        Node::Set(set) => {
            *out = out.or(set);
            false
        }
        Node::Seq(all) => all.iter().all(|node| begin(node, out)),
        // Every one counts, so do not stop at the first that can be empty.
        Node::Alt(all) => all
            .iter()
            .fold(false, |empty, node| begin(node, out) || empty),
        Node::Group(node, _) => begin(node, out),
        Node::Repeat { node, min, .. } => begin(node, out) || *min == 0,
        Node::Back(..) | Node::NamedBack(..) => {
            *out = CharSet::default().not();
            true
        }
        _ => true,
    }
}
/// Whether something can match nothing.
fn can_be_empty(node: &Node) -> bool {
    match node {
        Node::Char(_) | Node::Set(_) => false,
        Node::Seq(all) => all.iter().all(can_be_empty),
        Node::Alt(all) => all.iter().any(can_be_empty),
        Node::Group(node, _) => can_be_empty(node),
        Node::Repeat { node, min, .. } => *min == 0 || can_be_empty(node),
        _ => true,
    }
}

impl Compiler {
    fn emit(&mut self, inst: Inst) -> Result<usize, &'static str> {
        if self.code.len() >= MOST {
            return Err("the pattern is too long");
        }
        self.code.push(inst);
        Ok(self.code.len() - 1)
    }
    fn here(&self) -> u32 {
        self.code.len() as u32
    }
    fn register(&mut self) -> u32 {
        self.registers += 1;
        self.registers - 1
    }
    fn test(&self, node: &Node) -> Option<Test> {
        Some(match node {
            Node::Char(c) => Test::Char(*c),
            Node::Set(set) if set.count() == 2 => {
                let mut chars = set.chars();
                Test::Two(chars.next()?, chars.next()?)
            }
            Node::Set(set) => Test::Set(set.clone()),
            _ => return None,
        })
    }
    fn node(&mut self, node: &Node, back: bool) -> Result<(), &'static str> {
        if let Some(test) = self.test(node) {
            self.emit(Inst::One(test, back))?;
            return Ok(());
        }
        match node {
            Node::Empty | Node::Char(_) | Node::Set(_) | Node::NamedBack(..) => {}
            Node::Seq(all) if back => {
                for node in all.iter().rev() {
                    self.node(node, back)?;
                }
            }
            Node::Seq(all) => {
                let mut i = 0;
                while i < all.len() {
                    let text = all[i..].iter().map_while(|n| match n {
                        Node::Char(c) => Some(*c),
                        _ => None,
                    });
                    let text: Vec<u32> = text.collect();
                    // Half of a character may not match where the whole one is.
                    let plain = |c: &u32| !self.unicode || !(0xD800..0xE000).contains(c);
                    if text.len() > 1 && text.iter().all(plain) {
                        let mut units = vec![];
                        for c in &text {
                            match char::from_u32(*c) {
                                Some(c) => units.extend_from_slice(c.encode_utf16(&mut [0; 2])),
                                None => units.push(*c as u16),
                            }
                        }
                        self.emit(Inst::Text(units.into()))?;
                        i += text.len();
                        continue;
                    }
                    self.node(&all[i], back)?;
                    i += 1;
                }
            }
            Node::Alt(all) => {
                let mut ends = vec![];
                for (i, node) in all.iter().enumerate() {
                    if i + 1 == all.len() {
                        self.node(node, back)?;
                        break;
                    }
                    let fork = self.emit(Inst::Fork(0))?;
                    self.node(node, back)?;
                    ends.push(self.emit(Inst::Jump(0))?);
                    self.code[fork] = Inst::Fork(self.here());
                }
                for end in ends {
                    self.code[end] = Inst::Jump(self.here());
                }
            }
            Node::Group(node, group) => {
                let mark = self.register();
                self.emit(Inst::Mark(mark))?;
                self.node(node, back)?;
                self.emit(Inst::Close {
                    mark,
                    group: *group,
                    back,
                })?;
            }
            Node::Look {
                node,
                behind,
                negative,
            } => {
                let look = self.emit(Inst::Done)?;
                self.node(node, *behind)?;
                self.emit(Inst::Done)?;
                self.code[look] = Inst::Look {
                    negative: *negative,
                    end: self.here(),
                };
            }
            Node::Repeat {
                node,
                min,
                max,
                greedy,
                groups,
            } => self.repeat(node, (*min, *max), *greedy, *groups, back)?,
            Node::Start(lines) => {
                self.emit(Inst::Start(*lines))?;
            }
            Node::End(lines) => {
                self.emit(Inst::End(*lines))?;
            }
            Node::Word { negative, set } => {
                self.emit(Inst::Word(*negative, set.clone()))?;
            }
            Node::Back(groups, ignore_case) => {
                self.emit(Inst::Same {
                    groups: groups.as_slice().into(),
                    ignore_case: *ignore_case,
                    back,
                })?;
            }
        }
        Ok(())
    }
    fn repeat(
        &mut self,
        node: &Node,
        (min, max): (u32, u32),
        greedy: bool,
        groups: (u32, u32),
        back: bool,
    ) -> Result<(), &'static str> {
        if max == 0 {
            return Ok(());
        }
        if let Some(test) = self.test(node) {
            self.emit(Inst::Many {
                test,
                min,
                max,
                greedy,
                back,
            })?;
            return Ok(());
        }
        let clear = Inst::Clear(groups.0 + 1, groups.1 + 1);
        let clears = groups.0 < groups.1;
        let empty = can_be_empty(node);
        if min == 0 && !empty && (max == 1 || max == u32::MAX) {
            let head = self.here() as usize;
            self.emit(Inst::Done)?;
            if clears {
                self.emit(clear)?;
            }
            self.node(node, back)?;
            if max != 1 {
                self.emit(Inst::Jump(head as u32))?;
            }
            let exit = self.here();
            self.code[head] = if greedy {
                Inst::Fork(exit)
            } else {
                Inst::ForkTo(exit)
            };
            return Ok(());
        }
        let count = self.register();
        let mark = self.register();
        self.emit(Inst::Zero(count))?;
        let head = self.emit(Inst::Done)?;
        self.emit(Inst::Mark(mark))?;
        if clears {
            self.emit(clear)?;
        }
        self.node(node, back)?;
        self.emit(Inst::Again {
            count,
            mark,
            min,
            head: head as u32,
        })?;
        self.code[head] = Inst::Loop {
            count,
            min,
            max,
            greedy,
            exit: self.here(),
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The match and its groups, as text.
    fn exec(pattern: &str, flags: &str, text: &str) -> Option<Vec<Option<String>>> {
        let p = Program::new(&pattern.into(), &flags.into(), 1 << 20).unwrap();
        let text = JsStr::from(text);
        let found = p.exec(&text, 0, false, &mut || true).ok()??;
        let part = |r: &[usize]| (r[0] != usize::MAX).then(|| text.slice(r[0]..r[1]).to_text());
        Some(found.chunks(2).map(part).collect())
    }
    fn all(pattern: &str, flags: &str, text: &str) -> String {
        match exec(pattern, flags, text) {
            None => "no".into(),
            Some(all) => {
                let all: Vec<String> = all.into_iter().map(|t| t.unwrap_or("-".into())).collect();
                all.join(",")
            }
        }
    }

    #[test]
    fn matches() {
        for (pattern, flags, text, wanted) in [
            ("a|ab", "", "abc", "a"),
            ("((a)|(ab))((c)|(bc))", "", "abc", "abc,a,a,-,bc,-,bc"),
            ("a[a-z]{2,4}", "", "abcdefghi", "abcde"),
            ("a[a-z]{2,4}?", "", "abcdefghi", "abc"),
            ("(aa|aabaac|ba|b|c)*", "", "aabaac", "aaba,ba"),
            (
                "(z)((a+)?(b+)?(c))*",
                "",
                "zaacbbbcac",
                "zaacbbbcac,z,ac,a,-,c",
            ),
            ("(a*)*", "", "b", ",-"),
            ("(?:a*)*b", "", "aab", "aab"),
            ("(?=(a+))", "", "baaabac", ",aaa"),
            ("(?=(a+))a*b\\1", "", "baaabac", "aba,a"),
            (
                "(.*?)a(?!(a+)b\\2c)\\2(.*)",
                "",
                "baaabaac",
                "baaabaac,ba,-,abaac",
            ),
            ("(?<=\\$)\\d+", "", "a$42", "42"),
            ("(?<=(\\d+)(\\d+))$", "", "1053", ",1,053"),
            ("(?<=\\1(.))c", "", "abbc", "c,b"),
            ("(?<!a)b", "", "abcb", "b"),
            ("\\bfoo\\b", "", "a foo b", "foo"),
            ("^b$", "m", "a\nb\nc", "b"),
            (
                "(?<year>\\d{4})-(?<m>\\d\\d)",
                "",
                "on 2026-12",
                "2026-12,2026,12",
            ),
            ("K", "iu", "\u{212A}", "\u{212A}"),
            ("K", "i", "\u{212A}", "no"),
            ("^.$", "u", "\u{1F600}", "\u{1F600}"),
            ("^.$", "", "\u{1F600}", "no"),
            ("\\p{Lu}+", "u", "abCDe", "CD"),
            ("[\\p{L}--[a-z]]+", "v", "abCDe", "CD"),
            ("[\\q{abc|d|}]", "v", "xabc", ""),
            ("^[\\q{abc|d}]", "v", "abcd", "abc"),
            ("(?i:a)b", "", "Ab", "Ab"),
            ("(?i:a)b", "", "AB", "no"),
            ("\\101", "", "A", "A"),
            ("a{,2}", "", "a{,2}", "a{,2}"),
            ("[^x]", "i", "X", "no"),
            ("(?:(?<a>x)|(?<a>y))\\k<a>", "", "yy", "yy,-,y"),
            ("(?:ab){2,3}?", "", "ababab", "abab"),
            ("(?:a?){3}", "", "aa", "aa"),
            ("(?:^|a){2}b", "", "ab", "ab"),
            ("(?:|(a)){2}b", "", "ab", "ab,a"),
            ("(?:^|a){4000000000}b", "", "ab", "ab"),
        ] {
            assert_eq!(
                all(pattern, flags, text),
                wanted,
                "/{pattern}/{flags} on {text}"
            );
        }
    }
    #[test]
    fn errors() {
        for (pattern, flags) in [
            ("(", ""),
            (")", ""),
            ("a**", ""),
            ("{1}", ""),
            ("a{2,1}", ""),
            ("[b-a]", ""),
            ("\\1", "u"),
            ("{", "u"),
            ("(?<a>.)(?<a>.)", ""),
            ("\\k<b>(?<a>.)", ""),
            ("(?-:a)", ""),
            ("(?ii:a)", ""),
            ("\\p{Nope}", "u"),
            ("[^\\q{ab}]", "v"),
            ("[a&&b--c]", "v"),
            ("(?<=a)*", ""),
            ("a", "uv"),
            ("a", "gg"),
        ] {
            assert!(
                check(&pattern.into(), &flags.into(), 1 << 20).is_err(),
                "/{pattern}/{flags}"
            );
        }
    }
}
