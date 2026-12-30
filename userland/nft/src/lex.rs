//! The words of a ruleset.
use crate::ast::Span;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tok {
    /// A word, a name, an address, or a length of time.
    Word(String),
    Quoted(String),
    /// Text that ends with an asterisk.
    Wild(String),
    Number(String),
    Sign(&'static str),
    Newline,
    End,
    /// A character that no token begins with.
    Junk,
}

impl Tok {
    /// Whether this compares two things, or makes one number of them.
    pub fn is_operator(&self) -> bool {
        matches!(self, Tok::Sign("==" | "!=" | "<" | ">" | "<=" | ">=" | "&" | "|" | "^" | ")"))
    }
}

#[derive(Clone, Debug)]
pub struct Token {
    pub tok: Tok,
    pub at: Span,
    /// The text has a part in single quotes, and no variable is replaced in it.
    pub is_exact: bool,
}

/// Words that belong to the grammar everywhere, so that they name no table or chain.
const KEYWORDS: &[&str] = &[
    "accept", "add", "ah", "all", "arp", "auto-merge", "bridge", "cgroup", "chain", "comment", "comp", "constant",
    "continue", "counter", "cpu", "create", "ct", "day", "dccp", "define", "delete", "describe", "destroy", "device",
    "devices", "dnat", "drop", "dst", "dup", "dynamic", "ecn", "element", "elements", "esp", "ether", "exists",
    "expires", "export", "exthdr", "fib", "flags", "flow", "flowtable", "flush", "frag", "fwd", "gc-interval",
    "geneve", "get", "goto", "gre", "gretap", "handle", "hbh", "hook", "hour", "ibriport", "ibrname", "icmp",
    "icmpv6", "igmp", "iif", "iifgroup", "iifname", "iiftype", "import", "include", "index", "inet", "insert",
    "interval", "ip", "ip6", "ipsec", "jhash", "jump", "limit", "list", "log", "map", "mark", "masquerade", "meta",
    "mh", "missing", "monitor", "netdev", "nftrace", "notrack", "numgen", "obriport", "obrname", "offload", "oif",
    "oifgroup", "oifname", "oiftype", "osf", "pkttype", "policy", "position", "priority", "queue", "quota", "random",
    "redefine", "redirect", "reject", "rename", "replace", "reset", "return", "rt", "rt0", "rt2", "rtclassid",
    "rule", "ruleset", "sctp", "secmark", "set", "size", "skgid", "skuid", "snat", "socket", "srh", "symhash",
    "synproxy", "table", "tcp", "th", "time", "timeout", "tproxy", "type", "typeof", "udp", "udplite", "undefine",
    "update", "vlan", "vmap", "vni", "vxlan", "xt",
];

pub fn is_keyword(word: &str) -> bool {
    KEYWORDS.binary_search(&word).is_ok()
}

/// Whether a name can stand without quotes, as every name does that a file of rules gives. JSON and
/// other programs may give any text.
pub fn is_plain(name: &str) -> bool {
    let all = tokens(0, name.as_bytes());
    matches!(&all[..], [one, _] if matches!(&one.tok, Tok::Word(w) if w == name && !is_keyword(w)))
}
/// A name as a listing has it.
pub fn named(name: &str) -> String {
    if is_plain(name) { name.into() } else { quoted(name) }
}
/// Text in quotes. What has double quotes in it is in single quotes, and what has both is in
/// pieces that touch each other.
pub fn quoted(text: &str) -> String {
    if text.contains('"') { exactly(text) } else { format!("\"{text}\"") }
}
/// Text in which nothing is replaced when it is read.
pub fn exactly(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while !rest.is_empty() {
        let is_single = rest.starts_with('\'');
        let end = rest.find(|c| (c == '\'') != is_single).unwrap_or(rest.len());
        let sign = if is_single { '"' } else { '\'' };
        out.extend([&sign.to_string(), &rest[..end], &sign.to_string()]);
        rest = &rest[end..];
    }
    out
}
/// Text in quotes: what it says, how long it is with them, and whether single quotes are in it.
fn text_in_quotes(rest: &[u8]) -> Option<(Vec<u8>, usize, bool)> {
    let (mut out, mut at, mut is_exact) = (Vec::new(), 0, false);
    while let Some(sign @ (b'"' | b'\'')) = rest.get(at).copied() {
        // Two texts in double quotes are two texts.
        if at > 0 && sign == b'"' && rest[at - 1] == b'"' {
            break;
        }
        let inside = &rest[at + 1..];
        let Some(end) = inside.iter().position(|b| *b == sign) else { break };
        out.extend(&inside[..end]);
        is_exact |= sign == b'\'';
        at += end + 2;
    }
    (at > 0).then_some((out, at, is_exact))
}

impl Tok {
    pub fn is_name(&self) -> bool {
        matches!(self, Self::Word(w) if !is_keyword(w))
    }
    /// The token as a message about the grammar names it.
    pub fn name(&self) -> String {
        match self {
            Self::Word(w) if is_keyword(w) => w.clone(),
            Self::Word(_) => "string".into(),
            Self::Quoted(_) => "quoted string".into(),
            Self::Wild(_) => "string with a trailing asterisk".into(),
            Self::Number(_) => "number".into(),
            Self::Sign(s) => match *s {
                "{" | "}" | "$" | "=" | "(" | ")" | "[" | "]" | "|" => format!("'{s}'"),
                "," => "comma".into(),
                ":" => "colon".into(),
                ";" => "semicolon".into(),
                s => s.into(),
            },
            Self::Newline => "newline".into(),
            Self::End => "end of file".into(),
            Self::Junk => "junk".into(),
        }
    }
}

const SIGNS: &[&str] = &[
    "==", "!=", "<=", ">=", "<<", ">>", "{", "}", "(", ")", "[", "]", "$", "=", "<", ">", "!", ",", ":", ";", ".",
    "/", "-", "*", "@", "+", "&", "|", "^",
];

/// Words that stand for signs.
const WORDS: &[(&str, &str)] = &[
    ("eq", "=="), ("ne", "!="), ("lt", "<"), ("gt", ">"), ("le", "<="), ("ge", ">="), ("and", "&"), ("or", "|"),
    ("xor", "^"), ("not", "!"), ("lshift", "<<"), ("rshift", ">>"),
];

/// How long the longest prefix of `text` is that some rule accepts.
fn word(text: &[u8]) -> usize {
    let hex = |b: &u8| b.is_ascii_hexdigit();
    let digit = |b: &u8| b.is_ascii_digit();
    let count = |from: usize, f: &dyn Fn(&u8) -> bool| text[from..].iter().take_while(|b| f(b)).count();
    let mut best = 0;
    if text[0].is_ascii_alphabetic() || matches!(text[0], b'_' | b'.') {
        let inside = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'/' | b'-');
        best = count(0, &inside);
        if best == 1 && text[0] == b'.' {
            best = 0;
        }
    }
    // An address of IPv4: four numbers with periods between them.
    let mut at = 0;
    for part in 0..4 {
        let n = count(at, &digit);
        if !(1..=3).contains(&n) {
            break;
        }
        at += n;
        if part == 3 {
            best = best.max(at);
        } else if text.get(at) == Some(&b'.') {
            at += 1;
        } else {
            break;
        }
    }
    // An address of Ethernet, or one of IPv6, which may end like one of IPv4.
    // The longest of them has 45 characters.
    let run = text.iter().take(45).take_while(|b| hex(b) || matches!(b, b':' | b'.')).count();
    if text[..run].contains(&b':') {
        let ends = (3..=run).rev();
        let is_address = |n: &usize| {
            let shown = std::str::from_utf8(&text[..*n]).unwrap_or("");
            let mac = shown.split(':').count() == 6
                && shown.split(':').all(|p| (1..=2).contains(&p.len()) && !p.contains('.'));
            mac || shown.parse::<std::net::Ipv6Addr>().is_ok()
        };
        if let Some(n) = ends.into_iter().find(is_address) {
            best = best.max(n);
        } else if text.starts_with(b"::") {
            best = best.max(2);
        }
        // The class of a packet: two hexadecimal numbers, and nothing more of the same kind.
        let major = count(0, &hex);
        if (1..=4).contains(&major) && text.get(major) == Some(&b':') {
            let minor = count(major + 1, &hex);
            let end = major + 1 + minor;
            let after = text.get(end).copied().unwrap_or(b'\n');
            if (1..=4).contains(&minor) && !after.is_ascii_alphanumeric() && after != b'_' {
                best = best.max(end);
            }
        }
    }
    // A length of time.
    let (mut at, mut from) = (0, 0);
    loop {
        let n = count(at, &digit);
        if n == 0 {
            break;
        }
        let rest = &text[at + n..];
        let units = [&b"d"[..], b"h", b"m", b"s", b"ms"];
        let Some((i, unit)) =
            units.iter().enumerate().skip(from).rev().find(|(_, u)| rest.starts_with(u))
        else {
            break;
        };
        at += n + unit.len();
        from = i + 1;
        best = best.max(at);
    }
    best
}

fn number(text: &[u8]) -> usize {
    if text.len() > 2 && text[0] == b'0' && matches!(text[1], b'x' | b'X') && text[2].is_ascii_hexdigit() {
        return 2 + text[2..].iter().take_while(|b| b.is_ascii_hexdigit()).count();
    }
    text.iter().take_while(|b| b.is_ascii_digit()).count()
}

/// The tokens of one source. Comments and white space are left out, and so are the ends of lines
/// after a backslash.
pub fn tokens(source: u16, text: &[u8]) -> Vec<Token> {
    let mut out = Vec::new();
    let (mut at, mut line, mut start) = (0, 1, 0);
    while at < text.len() {
        let rest = &text[at..];
        let mut is_exact = false;
        let mut push = |tok: Tok, len: usize, line: u32, start: usize| {
            let span = Span {
                source,
                line,
                first: (at - start + 1) as u32,
                last: (at - start + len.max(1)) as u32,
            };
            out.push(Token { tok, at: span, is_exact: false });
            len
        };
        let shown = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        let len = match rest[0] {
            b' ' | b'\t' | b'\r' => {
                at += 1;
                continue;
            }
            b'\\' if rest.get(1) == Some(&b'\n') => {
                at += 2;
                (line, start) = (line + 1, at);
                continue;
            }
            b'#' => {
                // A comment that has its line to itself takes the end of the line too.
                let is_alone = text[start..at].iter().all(|b| matches!(b, b' ' | b'\t' | b'\r'));
                at += rest.iter().take_while(|b| **b != b'\n').count();
                if is_alone && at < text.len() {
                    at += 1;
                    (line, start) = (line + 1, at);
                }
                continue;
            }
            b'\n' => {
                push(Tok::Newline, 1, line, start);
                at += 1;
                (line, start) = (line + 1, at);
                continue;
            }
            b'"' | b'\'' => match text_in_quotes(rest) {
                Some((text, len, exact)) => {
                    is_exact = exact;
                    push(Tok::Quoted(shown(&text)), len, line, start)
                }
                None => push(Tok::Junk, 1, line, start),
            },
            _ => {
                // Two types of Ethernet begin with their number.
                let tag = ["8021ad", "8021q"].into_iter().find(|t| rest.starts_with(t.as_bytes()));
                let tag = tag.filter(|t| !rest.get(t.len()).is_some_and(u8::is_ascii_alphanumeric));
                let (w, n) = (tag.map_or_else(|| word(rest), str::len), number(rest));
                let sign = SIGNS.iter().find(|s| rest.starts_with(s.as_bytes()));
                if w > n {
                    let wild = rest.get(w) == Some(&b'*') || rest[w..].starts_with(b"\\*");
                    if wild {
                        let extra = if rest[w] == b'*' { 1 } else { 2 };
                        push(Tok::Wild(shown(&rest[..w + extra])), w + extra, line, start)
                    } else {
                        let word = shown(&rest[..w]);
                        let sign = WORDS.iter().find(|s| s.0 == word);
                        push(sign.map_or(Tok::Word(word), |s| Tok::Sign(s.1)), w, line, start)
                    }
                } else if n > 0 {
                    push(Tok::Number(shown(&rest[..n])), n, line, start)
                } else if let Some(sign) = sign {
                    push(Tok::Sign(sign), sign.len(), line, start)
                } else {
                    push(Tok::Junk, 1, line, start)
                }
            }
        };
        if let Some(last) = out.last_mut() {
            last.is_exact = is_exact;
        }
        for (i, _) in rest[..len].iter().enumerate().filter(|b| *b.1 == b'\n') {
            (line, start) = (line + 1, at + i + 1);
        }
        at += len;
    }
    let end = Span { source, line, first: 1, last: 1 };
    out.push(Token { tok: Tok::End, at: end, is_exact: false });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Vec<Tok> {
        let mut all: Vec<_> = tokens(0, text.as_bytes()).into_iter().map(|t| t.tok).collect();
        all.pop();
        all
    }

    #[test]
    fn a_word_is_as_long_as_it_can_be() {
        let word = |w: &str| Tok::Word(w.into());
        let number = |n: &str| Tok::Number(n.into());
        assert_eq!(read("22:accept"), [number("22"), Tok::Sign(":"), word("accept")]);
        assert_eq!(read("1:2}"), [word("1:2"), Tok::Sign("}")]);
        assert_eq!(read("1h5s 1w"), [word("1h5s"), number("1"), word("w")]);
        assert_eq!(read("fe80::1/64"), [word("fe80::1"), Tok::Sign("/"), number("64")]);
        assert_eq!(read("1.2.3.4.5"), [word("1.2.3.4"), word(".5")]);
        assert_eq!(read("eth*"), [Tok::Wild("eth*".into())]);
        assert_eq!(read("::ffff:1.2.3.4"), [word("::ffff:1.2.3.4")]);
        assert_eq!(read("aa:bb:cc:dd:ee:ff"), [word("aa:bb:cc:dd:ee:ff")]);
    }

    #[test]
    fn every_name_and_text_is_read_as_it_was_written() {
        for text in ["drop", "a b", "5", "say \"no\"", "it's", "'\"'", "\"'\"\"", "a\nb", "a*", "$x \"", "é", "{", "a#b", "\\"] {
            for shown in [named(text), quoted(text), exactly(text)] {
                assert_eq!(read(&format!("{shown};")), [Tok::Quoted(text.into()), Tok::Sign(";")], "{shown}");
            }
        }
        assert_eq!(named("eth0.5"), "eth0.5");
        assert!(tokens(0, exactly("$x").as_bytes())[0].is_exact);
        assert_eq!(read("\"a\"\"b\""), [Tok::Quoted("a".into()), Tok::Quoted("b".into())]);
    }

    #[test]
    fn keywords_are_in_order() {
        assert!(KEYWORDS.is_sorted());
    }
}
