//! The grammar of filters. Conditions are made as they are read, because `vlan` and its like
//! change what the words after them mean.
use super::graph::{Tree, ADD, AND, DIV, MOD, MUL, OR, SHL, SHR, SUB, XOR};
use super::lex::{self, Token, SYNTAX};
use super::make::{Dir, Kind, Maker, Number, Qualifier, Relation};
use crate::bpf;

type Made<T = Tree> = Result<T, String>;

/// How deep parentheses may be in each other, and how often the parts of a filter may change
/// between `and` and `or`.
const DEEPEST: usize = 200;
const MOST: usize = 20_000;

pub struct Parser<'a> {
    text: &'a str,
    at: usize,
    pub make: Maker,
    /// What a name without a keyword before it means.
    last: Last,
    depth: usize,
    parts: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Last {
    Start,
    /// The primitive before was none that a name can go on with.
    Nothing,
    Some(Qualifier),
}

impl<'a> Parser<'a> {
    pub fn new(text: &'a str, make: Maker) -> Self {
        Parser {
            text,
            at: 0,
            make,
            last: Last::Start,
            depth: 0,
            parts: 0,
        }
    }

    pub fn all(&mut self) -> Made {
        let tree = self.expression()?;
        match self.peek()? {
            Token::End => Ok(tree),
            _ => wrong(),
        }
    }

    fn peek(&self) -> Made<Token> {
        Ok(lex::next(&self.text[self.at..])?.0)
    }
    fn take(&mut self) -> Made<Token> {
        let (token, length) = lex::next(&self.text[self.at..])?;
        self.at += length;
        Ok(token)
    }
    /// Take this word or sign if it comes next.
    fn takes(&mut self, wanted: &str) -> Made<bool> {
        let (token, length) = lex::next(&self.text[self.at..])?;
        let found = matches!(token, Token::Word(w) | Token::Sign(w) if w == wanted);
        if found {
            self.at += length;
        }
        Ok(found)
    }
    fn needs(&mut self, wanted: &str) -> Made<()> {
        match self.takes(wanted)? {
            true => Ok(()),
            false => wrong(),
        }
    }
    fn deeper<T>(&mut self, inner: impl FnOnce(&mut Self) -> Made<T>) -> Made<T> {
        self.depth += 1;
        if self.depth > DEEPEST {
            return Err("filter expression is nested too deeply".into());
        }
        let made = inner(self);
        self.depth -= 1;
        made
    }

    fn expression(&mut self) -> Made {
        let mut tree = self.term()?;
        loop {
            let and = self.takes("and")?;
            if !and && !self.takes("or")? {
                return Ok(tree);
            }
            self.parts += 1;
            if self.parts > MOST {
                return Err("filter expression is too long".into());
            }
            let next = self.term()?;
            tree = if and { tree.and(next) } else { tree.or(next) };
        }
    }

    fn term(&mut self) -> Made {
        let mut not = false;
        while self.takes("not")? {
            not = !not;
        }
        let tree = self.primitive()?;
        Ok(if not { tree.not() } else { tree })
    }

    fn primitive(&mut self) -> Made {
        if let Some(tree) = self.relation()? {
            self.last = Last::Nothing;
            return Ok(tree);
        }
        let start = self.at;
        let word = match self.take()? {
            Token::Sign("(") => {
                let before = self.last;
                let tree = self.deeper(Self::expression)?;
                self.needs(")")?;
                self.last = match before {
                    Last::Start => Last::Nothing,
                    before => before,
                };
                return Ok(tree);
            }
            Token::Word(word) => word,
            Token::Sign(_) | Token::End => return wrong(),
            // A name alone: it goes on with what was said before it.
            _ => {
                self.at = start;
                return match self.last {
                    Last::Start => wrong(),
                    Last::Nothing => Err("syntax error in filter expression".into()),
                    Last::Some(qualifier) => self.id(qualifier),
                };
            }
        };
        let last = std::mem::replace(&mut self.last, Last::Nothing);
        if let Some(tree) = self.alone(word)? {
            return Ok(tree);
        }
        self.at = start;
        let proto = match Maker::proto(word) {
            Some(_) => {
                self.take()?;
                word
            }
            None => "",
        };
        let (from, next) = (self.at, self.take()?);
        let Token::Word(next) = next else {
            self.at = from;
            return self.proto_alone(proto);
        };
        // What can come after the name of a protocol, or without one.
        match next {
            "broadcast" => return self.make.broadcast(proto),
            "multicast" => return self.make.multicast(proto),
            "type" | "subtype" | "dir" => return self.wifi(next),
            _ => {}
        }
        self.at = from;
        let mut qualifier = Qualifier {
            proto,
            dir: self.direction()?,
            kind: Kind::Host,
        };
        let either = qualifier.dir == Dir::Any;
        let after = self.at;
        let kind = match self.take()? {
            Token::Word("host") => Some(Kind::Host),
            Token::Word("net") => Some(Kind::Net),
            Token::Word("port") => Some(Kind::Port),
            Token::Word("portrange") => Some(Kind::Range),
            Token::Word("proto") if either => Some(Kind::Proto),
            Token::Word("protochain") if either => Some(Kind::Chain),
            Token::Word("gateway") if either => Some(Kind::Gateway),
            _ => {
                self.at = after;
                None
            }
        };
        match kind {
            Some(kind) => qualifier.kind = kind,
            None if either => {
                self.last = last;
                return if proto.is_empty() {
                    wrong()
                } else {
                    self.last = Last::Nothing;
                    self.proto_alone(proto)
                };
            }
            None => {}
        }
        let tree = self.id(qualifier)?;
        self.last = Last::Some(qualifier);
        Ok(tree)
    }

    fn proto_alone(&mut self, proto: &'static str) -> Made {
        let ends = matches!(
            self.peek()?,
            Token::End | Token::Sign(")") | Token::Word("and" | "or")
        );
        if proto.is_empty() || !ends {
            return wrong();
        }
        self.make.abbreviation(proto)
    }

    fn direction(&mut self) -> Made<Dir> {
        let from = self.at;
        let first = match self.take()? {
            Token::Word("src") => Dir::From,
            Token::Word("dst") => Dir::To,
            Token::Word("addr1") => return Ok(Dir::Address(1)),
            Token::Word("addr2") => return Ok(Dir::Address(2)),
            Token::Word("addr3") => return Ok(Dir::Address(3)),
            Token::Word("addr4") => return Ok(Dir::Address(4)),
            Token::Word("ra") => return Ok(Dir::Receiver),
            Token::Word("ta") => return Ok(Dir::Sender),
            _ => {
                self.at = from;
                return Ok(Dir::Any);
            }
        };
        let (at, joined) = (self.at, self.take()?);
        let second = if matches!(joined, Token::Word("and" | "or")) {
            self.take()?
        } else {
            Token::End
        };
        match (first, second) {
            (Dir::From, Token::Word("dst")) | (Dir::To, Token::Word("src")) => {
                Ok(if joined == Token::Word("and") {
                    Dir::Both
                } else {
                    Dir::Either
                })
            }
            _ => {
                self.at = at;
                Ok(first)
            }
        }
    }

    /// Primitives that no protocol stands before.
    fn alone(&mut self, word: &'static str) -> Made<Option<Tree>> {
        Ok(Some(match word {
            "less" | "greater" => {
                let k = self.number()?;
                self.make.length(word == "less", k)
            }
            "inbound" | "outbound" => self.make.way(word == "inbound")?,
            "ifindex" => {
                let k = self.number()?;
                self.make.interface(k)?
            }
            "vlan" => {
                let id = self.number_maybe()?;
                self.make.vlan(id)?
            }
            "mpls" => {
                let label = self.number_maybe()?;
                self.make.mpls(label)?
            }
            "pppoed" => self.make.discovery()?,
            "pppoes" => {
                let session = self.number_maybe()?;
                self.make.session(session)?
            }
            "geneve" => {
                let network = self.number_maybe()?;
                self.make.geneve(network)?
            }
            "llc" => {
                let from = self.at;
                let kind = match self.take()? {
                    Token::Name(name) => Some(name),
                    Token::Word(name @ "rnr") => Some(name.into()),
                    _ => {
                        self.at = from;
                        None
                    }
                };
                self.make.llc(kind.as_deref())?
            }
            "on" | "rset" | "rnr" | "srnr" | "reason" | "action" => {
                match (word, self.take()?) {
                    ("rnr" | "srnr", Token::Number(_)) => {}
                    ("on" | "rset", Token::Name(_)) => {}
                    ("reason", Token::Name(name)) => {
                        let known = [
                            "match",
                            "bad-offset",
                            "fragment",
                            "short",
                            "normalize",
                            "memory",
                        ];
                        if !known.contains(&name.as_str()) {
                            return Err(format!("unknown PF reason \"{name}\""));
                        }
                    }
                    ("action", Token::Name(name)) => {
                        let known = ["pass", "accept", "block", "drop", "rdr", "nat", "binat"];
                        let more = ["nordr", "scrub"];
                        if !known.contains(&name.as_str()) && !more.contains(&name.as_str()) {
                            return Err(format!("unknown PF action \"{name}\""));
                        }
                    }
                    _ => return wrong(),
                }
                let word = match word {
                    "on" => "ifname",
                    "rset" => "ruleset",
                    word => word,
                };
                return Err(format!("{word} supported only on PF linktype"));
            }
            "vpi" | "vci" | "lane" | "metac" | "bcc" | "oam" | "oamf4" | "oamf4ec" | "oamf4sc"
            | "sc" | "ilmic" | "connectmsg" | "metaconnect" => {
                if word.starts_with('v') {
                    self.number()?;
                }
                // The original has two of the names like this in its message.
                let word = word
                    .replace("oamf4sc", "oam4sc")
                    .replace("oamf4ec", "oam4ec");
                return Err(format!("'{word}' supported only on raw ATM"));
            }
            _ => return Ok(None),
        }))
    }

    fn number(&mut self) -> Made<u32> {
        match self.take()? {
            Token::Number(k) => Ok(k),
            _ => wrong(),
        }
    }
    fn number_maybe(&mut self) -> Made<Option<u32>> {
        let from = self.at;
        let mut open = 0;
        while self.takes("(")? {
            open += 1;
        }
        let Token::Number(k) = self.take()? else {
            self.at = from;
            return Ok(None);
        };
        for _ in 0..open {
            self.needs(")")?;
        }
        Ok(Some(k))
    }

    /// `type`, `subtype`, and `dir`, for wireless frames.
    fn wifi(&mut self, word: &str) -> Made {
        let name = |parser: &mut Self| match parser.take()? {
            Token::Number(k) => Ok(Number::Is(k)),
            Token::Name(name) => Ok(Number::Named(name)),
            _ => wrong(),
        };
        match word {
            "type" => {
                let kind = name(self)?;
                let kind = self.make.wifi_type(kind)?;
                if !self.takes("subtype")? {
                    return self.make.wifi_is(kind, None);
                }
                let sub = name(self)?;
                self.make.wifi_is(kind, Some(sub))
            }
            "subtype" => match name(self)? {
                Number::Named(name) => self.make.wifi_subtype(&name),
                Number::Is(_) => wrong(),
            },
            _ => {
                let way = name(self)?;
                self.make.wifi_way(way)
            }
        }
    }

    /// What a keyword is about: one name or number, or several in parentheses.
    fn id(&mut self, q: Qualifier) -> Made {
        let mut not = false;
        while self.takes("not")? {
            not = !not;
        }
        let tree = match self.take()? {
            Token::Sign("(") => {
                let mut tree = self.deeper(|p| p.id(q))?;
                loop {
                    let and = self.takes("and")?;
                    if !and && !self.takes("or")? {
                        break;
                    }
                    let next = self.deeper(|p| p.id(q))?;
                    tree = if and { tree.and(next) } else { tree.or(next) };
                }
                self.needs(")")?;
                tree
            }
            Token::Number(k) => self.make.number(q, k)?,
            Token::Dotted(text) => {
                let slash = self.takes("/")?;
                if slash {
                    let bits = self.number()?;
                    self.make.net(q, &text, Some(bits), "")?
                } else if self.takes("mask")? {
                    let Token::Dotted(mask) = self.take()? else {
                        return wrong();
                    };
                    self.make.net(q, &text, None, &mask)?
                } else {
                    self.make.dotted(q, &text)?
                }
            }
            Token::Six(address, text) => {
                let bits = if self.takes("/")? {
                    Some(self.number()?)
                } else {
                    None
                };
                self.make.six(q, address, &text, bits)?
            }
            Token::Mac(mac) => self.make.mac(q, mac)?,
            Token::Station => return Err("aid supported only on ARCnet".into()),
            Token::Name(name) => self.make.name(q, &name)?,
            Token::Word(_) | Token::Sign(_) | Token::End => return wrong(),
        };
        Ok(if not { tree.not() } else { tree })
    }

    /// `EXPRESSION RELATION EXPRESSION`, or nothing if this is something else.
    fn relation(&mut self) -> Made<Option<Tree>> {
        let from = self.at;
        let left = match self.arithmetic(0) {
            Ok(left) => left,
            Err(Not::This) => {
                self.at = from;
                return Ok(None);
            }
            Err(Not::Right(text)) => return Err(text),
        };
        let Token::Sign(sign @ ("=" | "!=" | ">" | "<" | ">=" | "<=")) = self.peek()? else {
            self.at = from;
            return Ok(None);
        };
        self.take()?;
        let right = match self.arithmetic(0) {
            Ok(right) => right,
            Err(Not::This) => return wrong(),
            Err(Not::Right(text)) => return Err(text),
        };
        self.make.relation(&left, sign, &right).map(Some)
    }

    /// Operators bind as in C, but for `%` and `^`: they take all that comes after them.
    fn arithmetic(&mut self, least: u8) -> Result<Relation, Not> {
        let mut left = self.operand()?;
        loop {
            let from = self.at;
            let (op, binds) = match self.peek()? {
                Token::Sign("|") => (OR, 1),
                Token::Sign("&") => (AND, 2),
                Token::Sign("<<") => (SHL, 3),
                Token::Sign(">>") => (SHR, 3),
                Token::Sign("+") => (ADD, 4),
                Token::Sign("-") => (SUB, 4),
                Token::Sign("*") => (MUL, 5),
                Token::Sign("/") => (DIV, 5),
                Token::Sign("%") => (MOD, 9),
                Token::Sign("^") => (XOR, 9),
                _ => return Ok(left),
            };
            if binds <= least {
                self.at = from;
                return Ok(left);
            }
            self.take()?;
            self.parts += 1;
            if self.parts > MOST {
                return Err(Not::Right("filter expression is too long".into()));
            }
            let least = if binds == 9 { 0 } else { binds };
            self.depth += 1;
            if self.depth > DEEPEST {
                return Err(Not::Right("filter expression is nested too deeply".into()));
            }
            let right = self.arithmetic(least)?;
            self.depth -= 1;
            left = sum(op, left, right)?;
        }
    }

    fn operand(&mut self) -> Result<Relation, Not> {
        self.depth += 1;
        if self.depth > DEEPEST {
            return Err(Not::Right("filter expression is nested too deeply".into()));
        }
        let made = self.operand_inner();
        self.depth -= 1;
        made
    }
    fn operand_inner(&mut self) -> Result<Relation, Not> {
        match self.take()? {
            Token::Number(k) => Ok(Relation::Number(k)),
            Token::Word("len") => Ok(Relation::Length),
            Token::Sign("-") => Ok(match self.operand()? {
                Relation::Number(k) => Relation::Number(k.wrapping_neg()),
                other => Relation::Negative(Box::new(other)),
            }),
            Token::Sign("(") => {
                let inner = self.arithmetic(0)?;
                match self.takes(")")? {
                    true => Ok(inner),
                    false => Err(Not::This),
                }
            }
            Token::Word(proto) if Maker::proto(proto).is_some() => {
                if !self.takes("[")? {
                    return Err(Not::This);
                }
                let index = match self.arithmetic(0) {
                    Err(Not::This) => return Err(Not::Right(SYNTAX.into())),
                    other => other?,
                };
                let size = match self.takes(":")? {
                    true => self.number()?,
                    false => 1,
                };
                self.needs("]")?;
                Ok(self.make.load(proto, index, size)?)
            }
            _ => Err(Not::This),
        }
    }
}

/// Why no arithmetic was read: it is something else, or it is wrong.
enum Not {
    This,
    Right(String),
}
impl From<String> for Not {
    fn from(text: String) -> Self {
        Not::Right(text)
    }
}

fn wrong<T>() -> Made<T> {
    Err(SYNTAX.into())
}

fn sum(op: u16, left: Relation, right: Relation) -> Result<Relation, Not> {
    if let Relation::Number(k) = right {
        let text = match op {
            DIV if k == 0 => "division by zero",
            MOD if k == 0 => "modulus by zero",
            SHL | SHR if k > 31 => "shift by more than 31 bits",
            _ => "",
        };
        if !text.is_empty() {
            return Err(Not::Right(text.into()));
        }
        if let Relation::Number(a) = left {
            return Ok(Relation::Number(bpf::alu(op, a, k).unwrap_or(0)));
        }
        // What changes nothing, and what leaves nothing.
        match (op, k) {
            (ADD | SUB | OR | SHL | SHR, 0) => return Ok(left),
            (MUL | AND, 0) => return Ok(Relation::Nothing(Box::new(left))),
            _ => {}
        }
    }
    Ok(Relation::Sum(op, Box::new(left), Box::new(right)))
}
