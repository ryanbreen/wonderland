//! Commands and rulesets in JSON, in the shapes that libnftables-json(5) has. They become the same
//! commands that text does. A word or a member that is not known is an error that names it.
use crate::ast::*;
use crate::kx::{Limit, Log, Quota};
use crate::lex::{tokens, Tok};
use crate::parse::{timeout_states, Parser, Source};
use crate::proto::{self, family, Extra, Header};
use crate::stmt::{extra_field, field_of, presence_of, text_node, LEVELS};
use crate::types;
use bu_json::Json;
use std::cell::RefCell;

/// The messages of a mistake: what it is, then what it is in.
type R<T> = std::result::Result<T, Vec<String>>;

fn bad<T>(what: impl Into<String>) -> R<T> {
    Err(vec![what.into()])
}
trait Within<T> {
    /// Say what was read when the mistake was found.
    fn within(self, what: impl FnOnce() -> String) -> R<T>;
}
impl<T> Within<T> for R<T> {
    fn within(self, what: impl FnOnce() -> String) -> R<T> {
        self.map_err(|mut all| {
            all.push(what());
            all
        })
    }
}

/// A value, whose members keep their order.
#[derive(Clone, Debug, PartialEq)]
enum J {
    Null,
    Bool(bool),
    Number(String),
    Text(String),
    List(Vec<J>),
    Object(Vec<(String, J)>),
}

struct Reader<'a> {
    text: &'a str,
    at: usize,
}

/// Values may stand this deep within others.
const DEEPEST: usize = 31;

impl Reader<'_> {
    fn next(&mut self) -> Option<u8> {
        let rest = &self.text.as_bytes()[self.at..];
        self.at += rest.iter().take_while(|b| b.is_ascii_whitespace()).count();
        self.text.as_bytes().get(self.at).copied()
    }
    fn eat(&mut self, sign: u8) -> Option<()> {
        (self.next()? == sign).then(|| self.at += 1)
    }
    /// A value without parts, which the shared reader reads.
    fn leaf(&mut self) -> Option<Json> {
        let rest = &self.text.as_bytes()[self.at..];
        let len = if rest.first() == Some(&b'"') {
            let mut is_escaped = false;
            2 + rest[1..].iter().position(|b| {
                let ends = *b == b'"' && !is_escaped;
                is_escaped = *b == b'\\' && !is_escaped;
                ends
            })?
        } else {
            rest.iter().take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.')).count()
        };
        let found = Json::parse(self.text.get(self.at..self.at + len)?).ok()?;
        self.at += len;
        Some(found)
    }
    fn value(&mut self, depth: usize) -> Option<J> {
        if depth > DEEPEST {
            return None;
        }
        match self.next()? {
            open @ (b'[' | b'{') => {
                self.at += 1;
                let close = if open == b'[' { b']' } else { b'}' };
                let (mut items, mut members) = (Vec::new(), Vec::new());
                if self.next()? != close {
                    loop {
                        if open == b'[' {
                            items.push(self.value(depth + 1)?);
                        } else {
                            if self.next()? != b'"' {
                                return None;
                            }
                            let Json::String(name) = self.leaf()? else { return None };
                            self.eat(b':')?;
                            members.push((name, self.value(depth + 1)?));
                        }
                        if self.next()? != b',' {
                            break;
                        }
                        self.at += 1;
                    }
                }
                self.eat(close)?;
                Some(if open == b'[' { J::List(items) } else { J::Object(members) })
            }
            _ => Some(match self.leaf()? {
                Json::Null => J::Null,
                Json::Bool(b) => J::Bool(b),
                Json::Number(n) => J::Number(n),
                Json::String(s) => J::Text(s),
                _ => return None,
            }),
        }
    }
}

impl J {
    fn read(text: &[u8]) -> Option<Self> {
        let mut reader = Reader { text: std::str::from_utf8(text).ok()?, at: 0 };
        let first = reader.next()?;
        if !matches!(first, b'{' | b'[') {
            return None;
        }
        let value = reader.value(0)?;
        reader.next().is_none().then_some(value)
    }
    fn kind(&self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::Bool(true) => "true",
            Self::Bool(false) => "false",
            Self::Number(n) if n.contains(['.', 'e', 'E']) => "real",
            Self::Number(_) => "integer",
            Self::Text(_) => "string",
            Self::List(_) => "array",
            Self::Object(_) => "object",
        }
    }
    /// The name and the value of an object of one member.
    fn single(&self) -> Option<(&str, &J)> {
        match self {
            Self::Object(all) if all.len() == 1 => Some((&all[0].0, &all[0].1)),
            _ => None,
        }
    }
    fn text(&self, name: &str) -> R<&str> {
        match self {
            Self::Text(s) if s.contains('\0') => bad(format!("Value of {name} has a zero byte.")),
            Self::Text(s) => Ok(s),
            other => bad(format!("Value of {name} must be string (got {} instead).", other.kind())),
        }
    }
    fn number(&self, name: &str) -> R<u64> {
        match self {
            Self::Number(n) if self.kind() == "integer" => match n.parse() {
                Ok(n) => Ok(n),
                Err(_) => bad(format!("Value {n} of {name} is out of range.")),
            },
            other => bad(format!("Value of {name} must be integer (got {} instead).", other.kind())),
        }
    }
    /// One value, or each of a list.
    fn all(&self) -> &[J] {
        match self {
            Self::List(all) => all,
            one => std::slice::from_ref(one),
        }
    }
}

/// The members of an object, and which of them were read.
struct Members<'a> {
    of: &'a str,
    all: &'a [(String, J)],
    read: RefCell<Vec<bool>>,
}

impl<'a> Members<'a> {
    fn new(of: &'a str, value: &'a J) -> R<Self> {
        let all = match value {
            J::Object(all) => &all[..],
            J::Null => &[],
            other => return bad(format!("Value of {of} must be object (got {} instead).", other.kind())),
        };
        if let Some(twice) = all.iter().enumerate().find(|(i, m)| all[..*i].iter().any(|o| o.0 == m.0)) {
            return bad(format!("Property \"{}\" of {of} is given twice.", twice.1 .0));
        }
        Ok(Self { of, all, read: RefCell::new(vec![false; all.len()]) })
    }
    fn get(&self, name: &str) -> Option<&'a J> {
        let at = self.all.iter().position(|m| m.0 == name)?;
        self.read.borrow_mut()[at] = true;
        Some(&self.all[at].1)
    }
    fn need(&self, name: &str) -> R<&'a J> {
        self.get(name).ok_or_else(|| vec![format!("Object item not found: {name}")])
    }
    fn text(&self, name: &str) -> R<Option<&'a str>> {
        self.get(name).map(|v| v.text(name)).transpose()
    }
    fn number(&self, name: &str) -> R<Option<u64>> {
        self.get(name).map(|v| v.number(name)).transpose()
    }
    /// A length of time in milliseconds: a number of seconds, or text such as `1500ms`.
    fn span(&self, name: &str) -> R<Option<u64>> {
        if let Some(J::Text(text)) = self.get(name) {
            let found = crate::types::span(text).filter(|_| text.ends_with(['d', 'h', 'm', 's']));
            return found.map(Some).map_or_else(|| bad(format!("Value of {name} must be integer (got string instead).")), Ok);
        }
        Ok(self.number(name)?.map(|s| s.saturating_mul(1000)))
    }
    /// A number that has to fit in fewer bits.
    fn small<T: TryFrom<u64>>(&self, name: &str) -> R<Option<T>> {
        let Some(n) = self.number(name)? else { return Ok(None) };
        T::try_from(n).map(Some).or_else(|_| bad(format!("Value {n} of {name} is out of range.")))
    }
    fn boolean(&self, name: &str) -> R<bool> {
        match self.get(name) {
            None => Ok(false),
            Some(J::Bool(b)) => Ok(*b),
            Some(other) => bad(format!("Value of {name} must be boolean (got {} instead).", other.kind())),
        }
    }
    /// The bits of one word, or of a list of words.
    fn flags(&self, name: &str, what: &str, known: &[(&str, u32)]) -> R<u32> {
        let mut bits = 0;
        for (at, word) in self.get(name).map_or(&[][..], J::all).iter().enumerate() {
            let word = word.text(name)?;
            match known.iter().find(|k| k.0 == word) {
                Some(k) => bits |= k.1,
                None => return bad(format!("Unknown {what} flag '{word}'.")).within(|| format!("Invalid {what} flag at index {at}.")),
            }
        }
        Ok(bits)
    }
    fn family(&self, name: &str) -> R<Option<u8>> {
        match self.text(name)? {
            None => Ok(None),
            Some(word) => match family(word) {
                Some(f) => Ok(Some(f)),
                None => bad(format!("Unknown family '{word}'.")),
            },
        }
    }
    /// Nothing that was given may stay unread.
    fn done(self) -> R<()> {
        let read = self.read.borrow();
        match self.all.iter().zip(read.iter()).find(|m| !m.1) {
            Some(((name, _), _)) => bad(format!("Unknown property \"{name}\" of {}.", self.of)),
            None => Ok(()),
        }
    }
}

fn expr(node: Node) -> Expr {
    Expr::new(node, Span::default())
}
fn symbol(text: impl Into<String>) -> Expr {
    expr(Node::Symbol(text.into()))
}
fn boxed(value: Expr) -> Box<Expr> {
    Box::new(value)
}

/// Read an expression from its words in the grammar. Each is one token, whatever is in it.
fn by_words(words: &[&str], what: impl Fn() -> String) -> R<Expr> {
    let toks = words.iter().map(|w| match w.parse::<u64>() {
        Ok(_) => Tok::Number((*w).into()),
        Err(_) if *w == "." => Tok::Sign("."),
        Err(_) => Tok::Word((*w).into()),
    });
    let mut parser = Parser::new(Vec::new());
    parser.give(toks.collect());
    match parser.primary() {
        Ok(found) if *parser.tok() == Tok::End => Ok(found),
        Err(trouble) if !trouble.what.starts_with("syntax error") => bad(trouble.what),
        _ => bad(what()),
    }
}

/// A string that stands for a value.
fn text_value(text: &str) -> Expr {
    if let Some(name) = text.strip_prefix('@') {
        return expr(Node::Named(name.into()));
    }
    if text == "*" {
        return expr(Node::Any);
    }
    if text.ends_with('*') {
        return expr(text_node(text));
    }
    let is_plain = matches!(&tokens(0, text.as_bytes())[..], [one, _] if matches!(one.tok, Tok::Word(_) | Tok::Number(_) | Tok::Sign(_)));
    if is_plain { symbol(text) } else { expr(Node::Text(text.into(), false)) }
}

fn operation(word: &str) -> Option<Op> {
    [Op::And, Op::Or, Op::Xor, Op::Left, Op::Right].into_iter().find(|o| o.sign() == word)
}

fn fold(op: Op, items: &[J]) -> R<Expr> {
    if items.len() < 2 {
        return bad(format!("Binary operation {} needs two values.", op.sign()));
    }
    let mut out: Option<Expr> = None;
    for item in items {
        let next = value(item)?;
        out = Some(match out {
            None => next,
            Some(left) => expr(Node::Binary(op, boxed(left), boxed(next))),
        });
    }
    out.ok_or_else(Vec::new)
}

/// Any expression.
fn value(json: &J) -> R<Expr> {
    match json {
        J::Text(text) => Ok(text_value(json.text(text)?)),
        J::Number(n) if json.kind() == "integer" && !n.starts_with('-') => Ok(symbol(n.clone())),
        J::Number(n) => bad(format!("Value {n} is out of range.")),
        J::Bool(b) => Ok(symbol(if *b { "exists" } else { "missing" })),
        J::List(items) if items.is_empty() => bad("Empty array of values."),
        J::List(items) => Ok(expr(Node::List(items.iter().map(value).collect::<R<_>>()?))),
        J::Null => bad("Unexpected null in place of a value."),
        J::Object(_) => match json.single() {
            Some((word, inner)) => named_value(word, inner),
            None => bad("Malformed object (too many properties)."),
        },
    }
}

fn pair<'a>(m: &Members<'a>, first: &str, second: &str) -> R<(&'a J, &'a J)> {
    Ok((m.need(first)?, m.need(second)?))
}

fn named_value(word: &str, inner: &J) -> R<Expr> {
    if let Some(op) = operation(word) {
        let J::List(items) = inner else { return bad(format!("Value of {word} must be array (got {} instead).", inner.kind())) };
        return fold(op, items);
    }
    let list = |least: usize| match inner {
        J::List(items) if items.len() >= least => Ok(&items[..]),
        _ => bad(format!("Value of {word} must be an array of {least} values or more.")),
    };
    let node = match word {
        "concat" => Node::Concat(list(2)?.iter().map(value).collect::<R<_>>()?),
        "set" => Node::Set(elements(inner)?),
        "range" => match list(2)? {
            [a, b] => Node::Range(boxed(value(a)?), boxed(value(b)?)),
            _ => return bad("Value of range must be an array of 2 values."),
        },
        "prefix" => {
            let m = Members::new(word, inner)?;
            let (addr, len) = pair(&m, "addr", "len")?;
            let node = Node::Prefix(boxed(value(addr)?), u32::try_from(len.number("len")?).unwrap_or(u32::MAX));
            m.done()?;
            node
        }
        "map" | "vmap" => {
            let m = Members::new(word, inner)?;
            let (key, data) = pair(&m, "key", "data")?;
            let to = value(data)?;
            if !matches!(to.node, Node::Set(_) | Node::Named(_)) {
                return bad(format!("Invalid data of {word}: a set or a reference to a map is needed."));
            }
            let node = Node::Map(boxed(value(key)?), boxed(to));
            m.done()?;
            node
        }
        "accept" | "drop" | "continue" | "return" => {
            let code = match word {
                "accept" => 1,
                "drop" => 0,
                "continue" => -1,
                _ => -5,
            };
            Node::Verdict(code, None)
        }
        "jump" | "goto" => {
            let m = Members::new(word, inner)?;
            let to = symbol(m.need("target")?.text("target")?);
            m.done()?;
            Node::Verdict(if word == "jump" { -3 } else { -4 }, Some(boxed(to)))
        }
        "jhash" => {
            let m = Members::new(word, inner)?;
            let of = value(m.need("expr")?)?;
            let modulus = need_small(&m, "mod")?;
            let (seed, offset) = (m.small("seed")?, m.small("offset")?.unwrap_or(0));
            m.done()?;
            Node::Jhash { of: boxed(of), modulus, seed, offset }
        }
        "symhash" => {
            let m = Members::new(word, inner)?;
            let node = Node::Symhash { modulus: need_small(&m, "mod")?, offset: m.small("offset")?.unwrap_or(0) };
            m.done()?;
            node
        }
        "numgen" => {
            let m = Members::new(word, inner)?;
            let mode = m.need("mode")?.text("mode")?;
            let random = match mode {
                "inc" => false,
                "random" => true,
                _ => return bad(format!("Unknown numgen mode '{mode}'.")),
            };
            let node = Node::Numgen { random, modulus: need_small(&m, "mod")?, offset: m.small("offset")?.unwrap_or(0) };
            m.done()?;
            node
        }
        "elem" => return bad("A set element stands where a value is needed."),
        _ => return field(word, inner),
    };
    Ok(expr(node))
}
fn need_small<T: TryFrom<u64>>(m: &Members, name: &str) -> R<T> {
    m.need(name)?;
    m.small(name)?.ok_or_else(Vec::new)
}

/// What a packet has, or what is known of it.
fn field(word: &str, inner: &J) -> R<Expr> {
    let groups = [
        ("exthdr", proto::IPV6),
        ("tcp option", proto::TCP_OPTION),
        ("ip option", proto::IP_OPTION),
        ("sctp chunk", proto::SCTP_CHUNK),
        ("dccp option", proto::DCCP_OPTION),
    ];
    if let Some((_, group)) = groups.iter().find(|g| g.0 == word) {
        return extra(word, *group, inner);
    }
    if !["payload", "meta", "ct", "rt", "socket", "osf", "ipsec", "fib"].contains(&word) {
        return bad(format!("Unknown expression type '{word}'."));
    }
    let m = Members::new(word, inner)?;
    if word == "payload" {
        let found = payload(&m)?;
        m.done()?;
        return Ok(found);
    }
    let key = match word {
        "fib" => m.need("result")?.text("result")?,
        _ => m.need("key")?.text("key")?,
    };
    let mut words = vec![word];
    let level;
    match word {
        "ct" => {
            words.extend(m.text("dir")?);
            words.extend(m.text("family")?);
            words.extend(key.split(' '));
        }
        "ipsec" => {
            words.extend(m.text("dir")?);
            if let Some(n) = m.number("spnum")? {
                level = n.to_string();
                words.extend(["spnum", &level]);
            }
            words.extend(m.text("family")?);
            words.push(key);
        }
        "rt" => {
            words.extend(m.text("family")?);
            words.push(key);
        }
        "socket" => {
            words.push(key);
            if let Some(n) = m.number("level")? {
                level = n.to_string();
                words.extend(["level", &level]);
            }
        }
        "osf" => {
            if let Some(ttl) = m.text("ttl")? {
                words.extend(["ttl", ttl]);
            }
            words.push(key);
        }
        "fib" => {
            for (at, flag) in m.need("flags")?.all().iter().enumerate() {
                if at > 0 {
                    words.push(".");
                }
                words.push(flag.text("flags")?);
            }
            words.push(key);
        }
        _ => words.push(key),
    }
    let found = by_words(&words, || format!("Unknown {word} key '{}'.", words[1..].join(" ")))?;
    m.done()?;
    Ok(found)
}

fn payload(m: &Members) -> R<Expr> {
    let tunnel = match m.text("tunnel")? {
        None => None,
        Some(name) => match Header::named(name).filter(|h| h.is_tunnel()) {
            Some(header) => Some(header),
            None => return bad(format!("Unknown payload tunnel protocol '{name}'.")),
        },
    };
    if let Some(base) = m.text("base")? {
        let base = match base {
            "ll" => proto::LINK,
            "nh" => proto::NETWORK,
            "th" => proto::TRANSPORT,
            "ih" => proto::INNER,
            _ => return bad(format!("Invalid payload base '{base}'.")),
        };
        let (at, bits) = (need_small(m, "offset")?, need_small(m, "len")?);
        return Ok(expr(Node::Payload(crate::stmt::raw_payload(base, at, bits, tunnel))));
    }
    let name = m.need("protocol")?.text("protocol")?;
    let Some(header) = Header::named(name) else { return bad(format!("Unknown payload protocol '{name}'.")) };
    let word = m.need("field")?.text("field")?;
    let Some(at) = header.field(word) else { return bad(format!("Unknown {name} field '{word}'.")) };
    // The fields of the tunnel itself are not inside of it.
    let tunnel = tunnel.filter(|t| t.name != header.name);
    Ok(expr(field_of(header, at, tunnel)))
}

/// A field of an extension header, an option, or a chunk, or whether it is there.
fn extra(word: &str, group: u32, inner: &J) -> R<Expr> {
    let m = Members::new(word, inner)?;
    let raw = |kind, field, at, bits| Node::Exthdr(Exthdr { extra: None, group, kind, field, at, bits, present: false });
    let node = if group == proto::DCCP_OPTION {
        presence_of(None, group, need_small(&m, "type")?)
    } else if let Some(kind) = m.small("base")? {
        let (at, bits) = (need_small(&m, "offset")?, need_small(&m, "len")?);
        if group == proto::TCP_OPTION { crate::stmt::raw_option(kind, at, bits) } else { raw(kind, None, at, bits) }
    } else {
        let name = m.need("name")?;
        if let (J::Number(_), proto::TCP_OPTION) = (name, group) {
            presence_of(None, group, need_small(&m, "name")?)
        } else {
            let name = name.text("name")?;
            let Some(extra) = Extra::named(group, name) else { return bad(format!("Unknown {word} '{name}'.")) };
            match (m.text("field")?, m.number("offset")?) {
                (None, _) => presence_of(Some(extra), group, extra.kind),
                (Some(field), offset) => {
                    let full = offset.map_or_else(|| field.to_string(), |n| format!("{field}[{n}]"));
                    match extra.field(&full) {
                        Some(at) => extra_field(Some(extra), at),
                        None => return bad(format!("Unknown {name} field '{full}'.")),
                    }
                }
            }
        }
    };
    m.done()?;
    Ok(expr(node))
}

fn elements(json: &J) -> R<Vec<Elem>> {
    // `{"set": [...]}` may stand around the elements of a set too.
    let json = match json.single() {
        Some(("set", inner)) => inner,
        _ => json,
    };
    let all = json.all();
    if all.is_empty() {
        return bad("Empty set.");
    }
    all.iter()
        .enumerate()
        .map(|(at, item)| element(item).within(|| format!("Invalid set elem at index {at}.")))
        .collect()
}
const COUNTING: &[&str] = &["counter", "limit", "quota", "last", "ct count"];

fn element(json: &J) -> R<Elem> {
    if let J::List(parts) = json {
        let [key, data] = &parts[..] else { return bad("An element of a map must be an array of 2 values.") };
        let mut elem = element(key)?;
        elem.data = Some(value(data)?);
        return Ok(elem);
    }
    let Some(("elem", inner)) = json.single() else { return Ok(Elem::new(value(json)?)) };
    let m = Members::new("elem", inner)?;
    let mut elem = Elem::new(value(m.need("val")?)?);
    elem.timeout = m.span("timeout")?;
    elem.expires = m.span("expires")?;
    if let Some(ms) = m.number("expires_ms")? {
        elem.expires = Some(ms);
    }
    elem.comment = comment(&m)?;
    // What the element counts with stands beside its value, in the order of the set.
    for (name, inner) in m.all.iter().filter(|a| COUNTING.contains(&&a.0[..])) {
        m.get(name);
        elem.counters.push(statement(name, inner)?);
    }
    elem.counters.extend(counting(&m)?);
    m.done()?;
    Ok(elem)
}
/// The statements of a set or of an element.
fn counting(m: &Members) -> R<Vec<Stmt>> {
    let mut out = Vec::new();
    for item in m.get("stmt").map_or(&[][..], J::all) {
        match item.single() {
            Some((name, inner)) if COUNTING.contains(&name) => out.push(statement(name, inner)?),
            _ => return bad("Invalid set statement."),
        }
    }
    Ok(out)
}
fn comment(m: &Members) -> R<Option<String>> {
    match m.text("comment")? {
        Some(text) if text.len() > 128 => bad("comment too long, 128 characters maximum allowed"),
        text => Ok(text.map(String::from)),
    }
}

/// The name of a thing, or a map that gives it.
fn object_name(json: &J) -> R<Expr> {
    match json {
        J::Text(name) => Ok(expr(Node::Text(json.text(name)?.into(), false))),
        _ => value(json),
    }
}
/// `{"map": ...}` in place of the members of a statement.
fn is_reference(json: &J) -> bool {
    matches!(json, J::Text(_)) || matches!(json.single(), Some(("map", _)))
}

fn factor(unit: &str) -> R<u64> {
    match unit {
        "bytes" => Ok(1),
        "kbytes" => Ok(1 << 10),
        "mbytes" => Ok(1 << 20),
        _ => bad(format!("Unknown unit '{unit}', expecting bytes, kbytes or mbytes.")),
    }
}
fn limit(m: &Members, is_object: bool) -> R<Limit> {
    let mut limit = Limit { over: m.boolean("inv")?, ..Limit::default() };
    let rate = m.need("rate")?.number("rate")?;
    let per = match (m.text("per")?, is_object) {
        (Some(per), _) => per,
        (None, true) => "second",
        (None, false) => return bad("Object item not found: per"),
    };
    limit.unit = match per {
        "second" => 1,
        "minute" => 60,
        "hour" => 3600,
        "day" => 86400,
        "week" => 604_800,
        _ => return bad(format!("Unknown limit unit '{per}'.")),
    };
    let burst = m.small::<u32>("burst")?.unwrap_or(0);
    let burst_unit = m.text("burst_unit")?;
    // `unit` is the name that the manual page has for a limit with a name.
    match m.text("rate_unit")?.or(m.text("unit")?) {
        None | Some("packets") => {
            limit.rate = rate;
            limit.burst = if burst == 0 { 5 } else { burst };
        }
        Some(unit) => {
            limit.bytes = true;
            limit.rate = rate.wrapping_mul(factor(unit)?);
            limit.burst = u64::from(burst).wrapping_mul(factor(burst_unit.unwrap_or("bytes"))?) as u32;
        }
    }
    Ok(limit)
}

fn target(word: &str, inner: &J) -> R<Target> {
    let m = Members::new(word, inner)?;
    let known = [("random", 4), ("fully-random", 0x10), ("persistent", 8), ("netmap", 0x40)];
    let mut flags = m.flags("flags", "nat", &known)?;
    // An interval and a concatenation show in the address itself.
    flags |= m.flags("type_flags", "nat type", &[("prefix", 0x40), ("interval", 0), ("concat", 0)])?;
    let get = |name: &str| m.get(name).map(value).transpose();
    let target = Target { family: m.family("family")?, addr: get("addr")?, port: get("port")?, flags };
    m.done()?;
    Ok(target)
}

fn statement(word: &str, inner: &J) -> R<Stmt> {
    let act = act(word, inner)?;
    Ok(Stmt { act, at: Span::default() })
}

fn act(word: &str, inner: &J) -> R<Act> {
    let objects = [
        ("counter", COUNTER),
        ("limit", LIMIT),
        ("quota", QUOTA),
        ("synproxy", SYNPROXY),
        ("ct helper", HELPER),
        ("ct timeout", CT_TIMEOUT),
        ("ct expectation", EXPECTATION),
        ("secmark", SECMARK),
    ];
    if let Some((_, kind)) = objects.iter().find(|o| o.0 == word) {
        if is_reference(inner) {
            return Ok(Act::Object(*kind, object_name(inner)?));
        }
        if !matches!(word, "counter" | "limit" | "quota" | "synproxy") {
            return bad(format!("Invalid {word} reference."));
        }
    }
    let is_set = word == "set" || word == "map" && matches!(inner, J::Object(all) if all.iter().any(|m| m.0 == "op"));
    if is_set {
        return dynamic(word, inner);
    }
    let m = Members::new(word, inner);
    let act = match word {
        "accept" | "drop" | "continue" | "return" | "jump" | "goto" | "vmap" => {
            return Ok(Act::Verdict(named_value(word, inner)?));
        }
        "xt" => return bad("unsupported xtables compat expression, use iptables-nft with this ruleset"),
        "notrack" => return Ok(Act::Notrack),
        "reset" => return Ok(Act::Reset(value(inner)?)),
        "snat" => return Ok(Act::Nat(Translation::Snat, target(word, inner)?)),
        "dnat" => return Ok(Act::Nat(Translation::Dnat, target(word, inner)?)),
        "masquerade" => return Ok(Act::Nat(Translation::Masquerade, target(word, inner)?)),
        "redirect" => return Ok(Act::Nat(Translation::Redirect, target(word, inner)?)),
        "tproxy" => return Ok(Act::Tproxy(target(word, inner)?)),
        "match" => relation(m.as_ref().map_err(Clone::clone)?)?,
        "mangle" => {
            let m = m.as_ref().map_err(Clone::clone)?;
            let (key, to) = pair(m, "key", "value")?;
            Act::Set(value(key)?, value(to)?)
        }
        "counter" => {
            let m = m.as_ref().map_err(Clone::clone)?;
            Act::Counter { packets: m.number("packets")?.unwrap_or(0), bytes: m.number("bytes")?.unwrap_or(0) }
        }
        "limit" => Act::Limit(limit(m.as_ref().map_err(Clone::clone)?, false)?),
        "quota" => {
            let m = m.as_ref().map_err(Clone::clone)?;
            let amount = |name: &str, unit: &str| -> R<u64> {
                let unit = factor(m.text(unit)?.unwrap_or("bytes"))?;
                Ok(m.number(name)?.unwrap_or(0).wrapping_mul(unit))
            };
            m.need("val")?;
            Act::Quota(Quota { bytes: amount("val", "val_unit")?, used: amount("used", "used_unit")?, over: m.boolean("inv")? })
        }
        "last" => Act::Last(m.as_ref().map_err(Clone::clone)?.number("used")?),
        "ct count" => {
            let m = m.as_ref().map_err(Clone::clone)?;
            Act::Count { count: need_small(m, "val")?, over: m.boolean("inv")? }
        }
        "synproxy" => {
            let m = m.as_ref().map_err(Clone::clone)?;
            let (mss, wscale, flags) = proxy(m)?;
            Act::Synproxy { mss, wscale, flags }
        }
        "log" => log(m.as_ref().map_err(Clone::clone)?)?,
        "reject" => reject(m.as_ref().map_err(Clone::clone)?)?,
        "dup" => {
            let m = m.as_ref().map_err(Clone::clone)?;
            Act::Dup(Some(value(m.need("addr")?)?), m.get("dev").map(value).transpose()?)
        }
        "fwd" => {
            let m = m.as_ref().map_err(Clone::clone)?;
            let (family, addr) = (m.family("family")?, m.get("addr").map(value).transpose()?);
            if family.is_some() != addr.is_some() {
                return bad("Family and addr of fwd go together.");
            }
            Act::Fwd { family, addr, dev: value(m.need("dev")?)? }
        }
        "queue" => {
            let m = m.as_ref().map_err(Clone::clone)?;
            let to = m.get("num").map_or_else(|| Ok(symbol("0")), value)?;
            Act::Queue { to, flags: m.flags("flags", "queue", &[("bypass", 1), ("fanout", 2)])? as u16 }
        }
        "meter" => {
            let m = m.as_ref().map_err(Clone::clone)?;
            let name = expr(Node::Named(m.need("name")?.text("name")?.into()));
            let (key, timeout) = timed(m.need("key")?)?;
            let with = counting(m)?;
            Act::Meter { name, size: m.small("size")?.unwrap_or(0), key, timeout, with }
        }
        "flow" => {
            let m = m.as_ref().map_err(Clone::clone)?;
            let op = m.need("op")?.text("op")?;
            if op != "add" {
                return bad(format!("Unknown flow offload statement op '{op}'."));
            }
            Act::Flow(reference(m.need("flowtable")?, "flowtable reference in flow offload statement")?)
        }
        _ => return bad(format!("Unknown statement object '{word}'.")),
    };
    m?.done()?;
    Ok(act)
}

fn relation(m: &Members) -> R<Act> {
    let (left, right) = pair(m, "left", "right")?;
    let op = m.need("op")?.text("op")?;
    let left = value(left).within(|| "Invalid LHS of relational.".into())?;
    let right = value(right).within(|| "Invalid RHS of relational.".into())?;
    let rel = match op {
        "in" => Rel::Implicit,
        "==" => Rel::Eq,
        "!=" => Rel::Ne,
        "<" => Rel::Lt,
        ">" => Rel::Gt,
        "<=" => Rel::Le,
        ">=" => Rel::Ge,
        "!" => Rel::Not,
        _ => return bad(format!("Invalid relational op '{op}'.")),
    };
    Ok(Act::Match(rel, left, right))
}

fn reference(json: &J, what: &str) -> R<Expr> {
    match json {
        J::Text(name) if name.starts_with('@') => Ok(text_value(json.text("reference")?)),
        _ => bad(format!("Illegal {what}.")),
    }
}
/// A key, and how long it stays.
fn timed(json: &J) -> R<(Expr, Option<u64>)> {
    let Some(("elem", inner)) = json.single() else { return Ok((value(json)?, None)) };
    let m = Members::new("elem", inner)?;
    let found = (value(m.need("val")?)?, m.span("timeout")?);
    m.done()?;
    Ok(found)
}
fn dynamic(word: &str, inner: &J) -> R<Act> {
    let m = Members::new(word, inner)?;
    let op = match m.need("op")?.text("op")? {
        "add" => 0,
        "update" => 1,
        "delete" => 2,
        op => return bad(format!("Unknown set statement op '{op}'.")),
    };
    let (key, timeout) = timed(m.need("elem")?)?;
    let data = if word == "map" { Some(value(m.need("data")?)?) } else { None };
    let set = reference(m.need(word)?, "set reference in set statement")?;
    let with = counting(&m)?;
    m.done()?;
    Ok(Act::Dynset { op, set, key, data, timeout, with })
}

fn log(m: &Members) -> R<Act> {
    let level = match m.text("level")? {
        None => None,
        Some(word) => match LEVELS.iter().find(|l| l.0 == word) {
            Some(level) => Some(level.1),
            None => return bad(format!("Invalid log level '{word}'.")),
        },
    };
    let known =
        [("tcp sequence", 1), ("tcp options", 2), ("ip options", 4), ("skuid", 8), ("ether", 0x20), ("all", 0x2f)];
    let log = Log {
        prefix: m.text("prefix")?.map(String::from),
        group: m.small("group")?,
        snaplen: m.small("snaplen")?,
        threshold: m.small("queue-threshold")?,
        level,
        flags: m.flags("flags", "log", &known)?,
    };
    Ok(Act::Log(log, None))
}

fn reject(m: &Members) -> R<Act> {
    let code = m.get("expr").map(value).transpose()?;
    let kind = match m.text("type")? {
        None if code.is_some() => return bad("Object item not found: type"),
        None => return Ok(Act::Reject(Refusal::Default)),
        Some("tcp reset") if code.is_some() => return bad("A reject with tcp reset has no expr."),
        Some("tcp reset") => return Ok(Act::Reject(Refusal::Reset)),
        Some("icmp") => "icmp",
        Some("icmpv6") => "icmpv6",
        Some("icmpx") => "icmpx",
        Some(other) => return bad(format!("Unknown reject type '{other}'.")),
    };
    Ok(Act::Reject(Refusal::Icmp(kind, code.unwrap_or_else(|| symbol("0")))))
}

fn proxy(m: &Members) -> R<(u16, u8, u32)> {
    let (mss, wscale) = (m.small("mss")?, m.small("wscale")?);
    let mut flags = m.flags("flags", "synproxy", &[("timestamp", 8), ("sack-perm", 4)])?;
    flags |= u32::from(mss.is_some()) | u32::from(wscale.is_some()) << 1;
    Ok((mss.unwrap_or(0), wscale.unwrap_or(0), flags))
}

/// Statements in the order of their array.
fn statements(json: &J) -> R<Vec<Stmt>> {
    let J::List(items) = json else { return bad("Value of property \"expr\" must be an array.") };
    let mut out = Vec::new();
    for (at, item) in items.iter().enumerate() {
        let one = match (item, item.single()) {
            (_, Some((word, inner))) => statement(word, inner),
            (J::Object(_), _) => bad("Malformed object (too many properties)."),
            // A listing has a jump to a chain without a name as text.
            (J::Text(text), _) if text.starts_with("jump {") || text.starts_with("goto {") => {
                match crate::proof::read(text).map(|rule| rule.stmts) {
                    Some(mut stmts) if stmts.len() == 1 => Ok(stmts.remove(0)),
                    _ => bad("Invalid jump to a chain without a name."),
                }
            }
            _ => bad(format!("Unexpected expr array element of type {}, expected object.", item.kind())),
        };
        out.push(one.within(|| format!("Parsing expr array at index {at} failed."))?);
    }
    Ok(out)
}

// The things of a table.

fn name(text: &str) -> Name {
    Name { text: text.into(), at: Span::default() }
}

/// A type: one name, several, or that of an expression.
fn kind_of(json: &J) -> R<(Ty, Option<Expr>)> {
    if let Some(("typeof", inner)) = json.single() {
        return Ok((Ty::default(), Some(value(inner)?)));
    }
    let mut parts = Vec::new();
    for word in json.all() {
        let word = word.text("type")?;
        match types::named(word) {
            Some(ty) => parts.push(Part::of(ty)),
            None => return bad(format!("Invalid datatype '{word}'.")),
        }
    }
    if parts.is_empty() {
        return bad("Invalid set type.");
    }
    Ok((Ty(parts), None))
}

/// Give a command its thing: what is added, changed, or taken away.
fn change(verb: Verb, kind: &str, inner: &J) -> R<Task> {
    let m = Members::new(kind, inner)?;
    let family = m.family("family")?;
    let Some(family) = family else { return bad("Object item not found: family") };
    let mut path = Path { family: Some(family), ..Path::default() };
    let handle = m.number("handle")?;
    let is_gone = matches!(verb, Verb::Delete | Verb::Destroy);
    // A name says which one. Without it the handle does.
    let mut own_name = |m: &Members| -> R<Name> {
        match (m.text("name")?, handle) {
            (Some(text), _) => Ok(name(text)),
            (None, Some(n)) if is_gone => {
                path.handle = Some((n, Span::default()));
                Ok(Name::default())
            }
            _ => bad("Object item not found: name"),
        }
    };
    if kind == "table" {
        path.table = own_name(&m)?;
        let mut table = Table { family, name: path.table.text.clone(), ..Table::default() };
        table.flags = m.flags("flags", "table", &[("dormant", 1), ("owner", 2), ("persist", 4)])?;
        table.comment = comment(&m)?;
        m.done()?;
        return Ok(if is_gone { Task::One(verb, What::Table, path) } else { Task::Table(verb, path, table) });
    }
    let table = name(m.need("table")?.text("table")?);
    if kind == "rule" {
        path.table = table;
        return rule(verb, path, handle, m);
    }
    let own = own_name(&m)?;
    (path.table, path.name) = (table, own);
    let task = match kind {
        "chain" => {
            let chain = chain(&path, &m, is_gone)?;
            if is_gone { Task::One(verb, What::Chain, path) } else { Task::Chain(verb, path, Box::new(chain)) }
        }
        "set" | "map" => {
            let is_map = kind == "map";
            if is_gone {
                // A listing may be taken away again, so its members are known here too.
                let known = [
                    "type", "map", "flags", "elem", "timeout", "gc-interval", "size", "policy", "auto-merge", "comment",
                    "stmt",
                ];
                known.iter().for_each(|name| {
                        m.get(name);
                    });
                Task::One(verb, if is_map { What::Map } else { What::Set }, path)
            } else {
                let set = set(&path, &m, is_map)?;
                Task::Set(verb, path, Box::new(set))
            }
        }
        "element" => {
            let elems = elements(m.need("elem")?).within(|| "Invalid set.".into())?;
            Task::Elements(verb, path, elems)
        }
        "flowtable" => {
            let mut table = Flowtable { name: path.name.text.clone(), ..Flowtable::default() };
            table.flags = m.flags("flags", "flowtable", &[("offload", 1), ("counter", 2)])?;
            table.hook = hook(&m, false, is_gone)?;
            if is_gone { Task::One(verb, What::Flowtable, path) } else { Task::Flowtable(verb, path, table) }
        }
        _ => {
            let Some(kind) = object_kind(kind) else { return bad(format!("Unknown object '{kind}'.")) };
            let object = object(kind, &path, &m, is_gone)?;
            if is_gone { Task::One(verb, What::Object(kind), path) } else { Task::Object(verb, path, object) }
        }
    };
    m.done()?;
    Ok(task)
}

fn object_kind(word: &str) -> Option<u32> {
    let all = [COUNTER, QUOTA, HELPER, LIMIT, CT_TIMEOUT, SECMARK, EXPECTATION, SYNPROXY];
    all.into_iter().find(|kind| object_word(*kind) == word)
}

fn rule(verb: Verb, mut path: Path, handle: Option<u64>, m: Members) -> R<Task> {
    path.name = name(m.need("chain")?.text("chain")?);
    let at = |n| (n, Span::default());
    let index = m.number("index")?;
    match verb {
        Verb::Create => return bad("Create command not available for rules."),
        Verb::Replace if handle.is_none() => return bad("Handle is required when replacing a rule."),
        Verb::Delete | Verb::Destroy if handle.is_none() => return bad("Object item not found: handle"),
        _ => {}
    }
    // A listing has the handle of each rule, so where a rule is added it says nothing of the place.
    if verb != Verb::Add {
        path.handle = handle.map(at);
    }
    if !matches!(verb, Verb::Delete | Verb::Destroy) {
        path.index = index.map(at);
    }
    let mut rule = Rule { comment: comment(&m)?, ..Rule::default() };
    match m.get("expr") {
        Some(json) => rule.stmts = statements(json)?,
        None if matches!(verb, Verb::Delete | Verb::Destroy) => {}
        None => return bad("Object item not found: expr"),
    }
    m.done()?;
    Ok(Task::Rule(verb, path, rule))
}

fn devices(m: &Members) -> R<Vec<String>> {
    m.get("dev").map_or(&[][..], J::all).iter().map(|d| Ok(d.text("dev")?.to_string())).collect()
}
/// Where a chain or a flowtable sits, if it sits anywhere.
fn hook(m: &Members, is_chain: bool, is_gone: bool) -> R<Option<Hook>> {
    let (kind, word) = (if is_chain { m.text("type")? } else { None }, m.text("hook")?);
    let mut hook = Hook { devices: devices(m)?, ..Hook::default() };
    let priority = m.get("prio");
    let given = [kind.is_some() || !is_chain, word.is_some(), priority.is_some()];
    if is_gone || is_chain && given == [false; 3] && hook.devices.is_empty() {
        return Ok(None);
    }
    if let Some(missing) = given.iter().position(|g| !g) {
        return bad(format!("Object item not found: {}", ["type", "hook", "prio"][missing]));
    }
    let (kind, word) = (kind.unwrap_or(""), word.unwrap_or(""));
    if is_chain && !["filter", "nat", "route"].contains(&kind) {
        return bad(format!("Invalid chain type '{kind}'."));
    }
    let known = ["prerouting", "input", "forward", "output", "postrouting", "ingress", "egress"];
    if !known.contains(&word) {
        return bad(format!("Invalid {} hook '{word}'.", if is_chain { "chain" } else { "flowtable" }));
    }
    (hook.kind, hook.hook) = (kind.into(), word.into());
    let shown = match priority {
        Some(J::Text(text)) => text.clone(),
        Some(J::Number(n)) if n.parse::<i32>().is_ok() => n.clone(),
        _ => return bad("Invalid prio: a number or the name of a priority is needed."),
    };
    let mut parser = Parser::new(Vec::new());
    parser.add(Source { name: String::new(), text: shown.clone().into_bytes(), from: None, is_command: false });
    match parser.priority(&mut hook) {
        Ok(()) if *parser.tok() == Tok::End => Ok(Some(hook)),
        _ => bad(format!("Invalid prio '{shown}'.")),
    }
}

fn chain(path: &Path, m: &Members, is_gone: bool) -> R<Chain> {
    let mut chain = Chain { name: path.name.text.clone(), comment: comment(m)?, ..Chain::default() };
    chain.hook = hook(m, true, is_gone)?;
    chain.policy = match m.text("policy")? {
        None => None,
        Some("accept") => Some(1),
        Some("drop") => Some(0),
        Some(other) => return bad(format!("Unknown policy '{other}'.")),
    };
    chain.flags = m.flags("flags", "chain", &[("offload", 2)])?;
    Ok(chain)
}

fn set(path: &Path, m: &Members, is_map: bool) -> R<Set> {
    let mut set = Set { name: path.name.text.clone(), is_map, ..Set::default() };
    let known = [("constant", CONSTANT), ("interval", INTERVAL), ("timeout", TIMEOUT), ("dynamic", DYNAMIC)];
    set.flags = m.flags("flags", "set", &known)?;
    let Some(kind) = m.get("type") else { return bad("Invalid set type.") };
    (set.key, set.key_of) = kind_of(kind).within(|| "Invalid set type.".into())?;
    if is_map {
        let data = m.need("map")?;
        match data {
            J::Text(word) if word == "verdict" => set.data = Some(Ty::one(&types::VERDICT, 0)),
            J::Text(word) if object_kind(word).is_some() => {
                set.object = object_kind(word).unwrap_or(0);
                set.flags |= OBJECTS;
            }
            _ => {
                let (ty, of) = kind_of(data).within(|| "Invalid map type.".into())?;
                if of.is_none() { set.data = Some(ty) } else { set.data_of = of }
            }
        }
        if set.object == 0 {
            set.flags |= MAP;
        }
    }
    if let Some(elems) = m.get("elem").filter(|e| !e.all().is_empty()) {
        let elems = elements(elems).within(|| "Invalid set elem expression.".into())?;
        // The form has no word for a map to ranges. Its values show that it is one.
        set.data_ranges = elems.iter().any(|e| matches!(&e.data, Some(d) if matches!(d.node, Node::Range(..) | Node::Prefix(..))));
        set.elems = Some(elems);
    }
    set.timeout = m.span("timeout")?;
    if set.timeout.is_some() {
        set.flags |= TIMEOUT;
    }
    set.gc = m.span("gc-interval")?;
    set.size = m.small("size")?;
    set.policy = match m.text("policy")? {
        None => None,
        Some("performance") => Some(0),
        Some("memory") => Some(1),
        Some(other) => return bad(format!("Unknown set policy '{other}'.")),
    };
    set.merge = m.boolean("auto-merge")?;
    set.comment = comment(m)?;
    set.with = counting(m)?;
    Ok(set)
}

fn object(kind: u32, path: &Path, m: &Members, is_gone: bool) -> R<Object> {
    let comment = comment(m)?;
    let layer = || -> R<u16> {
        let known = [("ip", 2), ("ip6", 10), ("inet", 1), ("arp", 3), ("bridge", 7), ("netdev", 5)];
        match m.text("l3proto")? {
            None => Ok(0),
            Some(word) => match known.iter().find(|k| k.0 == word) {
                Some(k) => Ok(k.1),
                None => bad(format!("Invalid {} l3proto '{word}'.", object_word(kind))),
            },
        }
    };
    let protocol = || -> R<u8> {
        match m.text("protocol")? {
            Some("tcp") => Ok(6),
            Some("udp") => Ok(17),
            Some(word) => bad(format!("Invalid {} protocol '{word}'.", object_word(kind))),
            None if is_gone => Ok(0),
            None => bad("Object item not found: protocol"),
        }
    };
    let thing = match kind {
        COUNTER => {
            Thing::Counter { packets: m.number("packets")?.unwrap_or(0), bytes: m.number("bytes")?.unwrap_or(0) }
        }
        QUOTA => Thing::Quota(Quota {
            bytes: m.number("bytes")?.unwrap_or(0),
            used: m.number("used")?.unwrap_or(0),
            over: m.boolean("inv")?,
        }),
        LIMIT if is_gone => {
            for name in ["rate", "per", "burst", "unit", "rate_unit", "burst_unit", "inv"] {
                m.get(name);
            }
            Thing::Limit(Limit::default())
        }
        LIMIT => Thing::Limit(limit(m, true)?),
        HELPER => Thing::Helper {
            kind: match m.text("type")? {
                Some(kind) => kind.into(),
                None if is_gone => String::new(),
                None => return bad("Object item not found: type"),
            },
            protocol: protocol()?,
            family: layer()?,
        },
        CT_TIMEOUT => {
            let protocol = protocol()?;
            let mut policy = Vec::new();
            let mut add = |state: &str, seconds: u32| match timeout_states(protocol).iter().position(|s| s.0 == state) {
                Some(at) => {
                    policy.push((at as u16, seconds));
                    Ok(())
                }
                None => bad(format!("Unknown state '{state}' of this protocol.")),
            };
            if let Some(inner) = m.get("policy") {
                let states = Members::new("policy", inner)?;
                for (state, _) in states.all {
                    add(state, need_small(&states, state)?)?;
                }
            }
            if let Some(state) = m.text("state")? {
                add(state, need_small(m, "value")?)?;
            }
            Thing::Timeout { protocol, family: layer()?, policy }
        }
        SECMARK => Thing::Secmark(m.text("context")?.unwrap_or("").into()),
        EXPECTATION => Thing::Expectation {
            protocol: protocol()?,
            family: layer()?,
            port: m.small("dport")?.unwrap_or(0),
            timeout: m.small("timeout")?.unwrap_or(0),
            size: m.small("size")?.unwrap_or(0),
        },
        _ => {
            let (mss, wscale, flags) = proxy(m)?;
            Thing::Synproxy { mss, wscale, flags }
        }
    };
    Ok(Object { name: path.name.text.clone(), at: Span::default(), thing, comment, handle: 0 })
}

/// `list`, `reset`, and `flush`: one thing, or all of a kind.
fn look(verb: Verb, word: &str, inner: &J) -> R<Task> {
    let m = Members::new(word, inner)?;
    let verb_word = match verb {
        Verb::List => "list",
        Verb::Reset => "reset",
        _ => "flush",
    };
    let one = |what: What| Some((what, true));
    let all = |what: What| Some((what, false));
    let found = match (word, verb) {
        ("ruleset", _) => all(What::Ruleset),
        ("tables", Verb::List) => all(What::Table),
        ("chains", Verb::List) => all(What::Chain),
        ("sets", Verb::List) => all(What::Set),
        ("maps", Verb::List) => all(What::Map),
        ("meters", Verb::List) => all(What::Meter),
        ("flowtables", Verb::List) => all(What::Flowtable),
        ("counters", Verb::List | Verb::Reset) => all(What::Object(COUNTER)),
        ("quotas", Verb::List | Verb::Reset) => all(What::Object(QUOTA)),
        ("limits", Verb::List) => all(What::Object(LIMIT)),
        ("secmarks", Verb::List) => all(What::Object(SECMARK)),
        ("synproxys", Verb::List) => all(What::Object(SYNPROXY)),
        ("ct helpers", Verb::List) => all(What::Object(HELPER)),
        ("rules", Verb::Reset) => all(What::Rule),
        ("rule", Verb::Reset) => one(What::Rule),
        ("table", Verb::List | Verb::Flush) => one(What::Table),
        ("chain", Verb::List | Verb::Flush) => one(What::Chain),
        ("set", _) => one(What::Set),
        ("map", _) => one(What::Map),
        ("meter", Verb::List | Verb::Flush) => one(What::Meter),
        ("flowtable", Verb::List) => one(What::Flowtable),
        ("counter" | "quota", Verb::Reset) | (_, Verb::List) => object_kind(word).and_then(|k| one(What::Object(k))),
        _ => None,
    };
    if word == "element" && verb == Verb::Reset {
        return change(verb, word, inner);
    }
    let Some((what, is_one)) = found else {
        return bad(format!("Unknown object passed to {verb_word} command."));
    };
    let mut path = Path { family: m.family("family")?, ..Path::default() };
    if is_one {
        if path.family.is_none() {
            return bad("Object item not found: family");
        }
        let text = |name: &str| -> R<Name> { Ok(self::name(m.need(name)?.text(name)?)) };
        match what {
            What::Table => path.table = text("name")?,
            What::Rule => {
                (path.table, path.name) = (text("table")?, text("chain")?);
                path.handle = Some((m.need("handle")?.number("handle")?, Span::default()));
            }
            _ => (path.table, path.name) = (text("table")?, text("name")?),
        }
        m.get("handle");
    } else {
        let has_table = !matches!(what, What::Ruleset | What::Table | What::Chain | What::Meter);
        if let Some(table) = if has_table { m.text("table")? } else { None } {
            path.table = name(table);
        }
        if let Some(chain) = if what == What::Rule { m.text("chain")? } else { None } {
            path.name = name(chain);
        }
        if what == What::Object(HELPER) && path.table.text.is_empty() {
            return bad("Listing ct helpers requires table reference.");
        }
    }
    m.done()?;
    Ok(if is_one { Task::One(verb, what, path) } else { Task::All(verb, what, path) })
}

fn command(json: &J) -> R<Option<Task>> {
    let (word, inner) = match json {
        J::Object(all) => match &all[..] {
            [one] => (&one.0[..], &one.1),
            _ => return bad("Malformed object (too many properties)."),
        },
        other => return bad(format!("Unexpected command array element of type {}, expected object.", other.kind())),
    };
    if word == "metainfo" {
        let m = Members::new(word, inner)?;
        if let Some(version) = m.number("json_schema_version")?.filter(|v| *v > 1) {
            let what = format!("Schema version {version} not supported, maximum supported version is 1");
            return bad(what).within(|| "Metainfo verification failed.".into());
        }
        m.get("version");
        m.get("release_name");
        m.done()?;
        return Ok(None);
    }
    let verb = match word {
        "add" => Verb::Add,
        "create" => Verb::Create,
        "insert" => Verb::Insert,
        "replace" => Verb::Replace,
        "delete" => Verb::Delete,
        "destroy" => Verb::Destroy,
        "list" => Verb::List,
        "reset" => Verb::Reset,
        "flush" => Verb::Flush,
        "rename" => {
            let Some(("chain", inner)) = inner.single() else { return bad("Object item not found: chain") };
            let m = Members::new("chain", inner)?;
            let text = |name: &str| -> R<Name> { Ok(self::name(m.need(name)?.text(name)?)) };
            let mut path = Path { family: m.family("family")?, table: text("table")?, ..Path::default() };
            path.name = text("name")?;
            if path.family.is_none() {
                return bad("Object item not found: family");
            }
            let to = text("newname")?;
            m.get("handle");
            m.done()?;
            return Ok(Some(Task::Rename(path, to)));
        }
        // An object without a command, as listings have it, is added.
        _ => return add(Verb::Add, "add", word, inner).map(Some),
    };
    let Some((kind, thing)) = inner.single() else {
        return match inner {
            J::Object(_) => bad("Malformed object (too many properties)."),
            other => bad(format!("Value of {word} command must be object (got {} instead).", other.kind())),
        };
    };
    match verb {
        Verb::List | Verb::Reset | Verb::Flush => look(verb, kind, thing),
        Verb::Insert | Verb::Replace if kind != "rule" => bad("Object item not found: rule"),
        _ => add(verb, word, kind, thing),
    }
    .map(Some)
}
fn add(verb: Verb, word: &str, kind: &str, inner: &J) -> R<Task> {
    let known = ["table", "chain", "rule", "set", "map", "element", "flowtable"];
    if !known.contains(&kind) && object_kind(kind).is_none() {
        return bad(format!("Unknown object '{kind}' passed to {word} command."));
    }
    change(verb, kind, inner)
}

/// The commands of a text in JSON, or its mistakes. A text that is no JSON is none of ours.
pub fn commands(text: &[u8]) -> Option<std::result::Result<Vec<Command>, Vec<Trouble>>> {
    let json = J::read(text)?;
    let all = || -> R<Vec<Command>> {
        let m = Members::new("the document", &json)?;
        let J::List(items) = m.need("nftables")? else { return bad("Value of property \"nftables\" must be an array.") };
        m.done()?;
        let mut out = Vec::new();
        for (at, item) in items.iter().enumerate() {
            let task = command(item).within(|| format!("Parsing command array at index {at} failed."))?;
            out.extend(task.map(|task| Command { task, at: Span::default() }));
        }
        Ok(out)
    };
    Some(all().map_err(|what| what.into_iter().map(|w| Trouble::new(Span::default(), w)).collect()))
}

/// The rule of one thing of a listing.
pub fn one_rule(line: &str) -> Option<Rule> {
    match command(&J::read(line.as_bytes())?).ok()?? {
        Task::Rule(_, _, rule) => Some(rule),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mistake(text: &str) -> String {
        match commands(text.as_bytes()) {
            Some(Err(all)) => all[0].what.clone(),
            other => format!("{other:?}"),
        }
    }

    #[test]
    fn what_is_not_known_is_named() {
        let rule = |s: &str| {
            format!(r#"{{"nftables":[{{"add":{{"rule":{{"family":"ip","table":"t","chain":"c","expr":[{s}]}}}}}}]}}"#)
        };
        assert_eq!(mistake(&rule(r#"{"foo":1}"#)), "Unknown statement object 'foo'.");
        assert_eq!(mistake(&rule(r#"{"counter":{"packets":1,"foo":2}}"#)), "Unknown property \"foo\" of counter.");
        assert_eq!(mistake(&rule(r#"{"reject":{"type":"zz"}}"#)), "Unknown reject type 'zz'.");
        assert_eq!(
            mistake(&rule(r#"{"match":{"op":"==","left":{"payload":{"protocol":"tcp","field":"zz"}},"right":1}}"#)),
            "Unknown tcp field 'zz'."
        );
        assert_eq!(mistake(r#"{"nftables":[{"add":{"foo":{}}}]}"#), "Unknown object 'foo' passed to add command.");
    }

    #[test]
    fn a_text_is_no_json_unless_all_of_it_is() {
        assert!(commands(b"list ruleset").is_none());
        assert!(commands(b"{\"nftables\":[]} x").is_none());
        assert!(commands(b"{\"nftables\":[}").is_none());
        assert!(commands("[".repeat(100_000).as_bytes()).is_none());
        assert!(matches!(commands(b"{\"nftables\":[]}"), Some(Ok(all)) if all.is_empty()));
    }
}
