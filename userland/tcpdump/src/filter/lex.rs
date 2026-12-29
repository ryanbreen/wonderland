//! The words of a filter.
use std::net::Ipv6Addr;

#[derive(Clone, Debug, PartialEq)]
pub enum Token {
    Number(u32),
    /// Two to four numbers with dots between them.
    Dotted(String),
    Six(Ipv6Addr, String),
    Mac([u8; 6]),
    /// A link address of ARCnet.
    Station,
    Name(String),
    /// A word of the language, by its own name whatever way it was written.
    Word(&'static str),
    Sign(&'static str),
    End,
}

/// Words with another spelling, and what they stand for.
const OTHERS: &[(&str, &str)] = &[
    ("ether", "link"),
    ("fddi", "link"),
    ("tr", "link"),
    ("wlan", "link"),
    ("ppp", "link"),
    ("slip", "link"),
    ("es-is", "esis"),
    ("is-is", "isis"),
    ("direction", "dir"),
    ("address1", "addr1"),
    ("address2", "addr2"),
    ("address3", "addr3"),
    ("address4", "addr4"),
    ("length", "len"),
    ("ifname", "on"),
    ("ruleset", "rset"),
    ("rulenum", "rnr"),
    ("subrulenum", "srnr"),
];
const WORDS: &[&str] = &[
    "aarp",
    "action",
    "addr1",
    "addr2",
    "addr3",
    "addr4",
    "ah",
    "and",
    "arp",
    "atalk",
    "bcc",
    "broadcast",
    "byte",
    "carp",
    "clnp",
    "connectmsg",
    "csnp",
    "decnet",
    "dir",
    "dst",
    "esis",
    "esp",
    "gateway",
    "geneve",
    "greater",
    "host",
    "icmp",
    "icmp6",
    "ifindex",
    "igmp",
    "igrp",
    "iih",
    "ilmic",
    "inbound",
    "ip",
    "ip6",
    "ipx",
    "isis",
    "iso",
    "l1",
    "l2",
    "lane",
    "lat",
    "len",
    "less",
    "link",
    "llc",
    "lsp",
    "mask",
    "metac",
    "metaconnect",
    "mopdl",
    "moprc",
    "mpls",
    "multicast",
    "net",
    "netbeui",
    "not",
    "oam",
    "oamf4",
    "oamf4ec",
    "oamf4sc",
    "on",
    "or",
    "outbound",
    "pim",
    "port",
    "portrange",
    "pppoed",
    "pppoes",
    "proto",
    "protochain",
    "psnp",
    "ra",
    "radio",
    "rarp",
    "reason",
    "rnr",
    "rset",
    "sc",
    "sca",
    "sctp",
    "snp",
    "src",
    "srnr",
    "stp",
    "subtype",
    "ta",
    "tcp",
    "type",
    "udp",
    "vci",
    "vlan",
    "vpi",
    "vrrp",
];
/// Names that stand for a number.
const NUMBERS: &[(&str, u32)] = &[
    ("icmptype", 0),
    ("icmpcode", 1),
    ("icmp-echoreply", 0),
    ("icmp-unreach", 3),
    ("icmp-sourcequench", 4),
    ("icmp-redirect", 5),
    ("icmp-echo", 8),
    ("icmp-routeradvert", 9),
    ("icmp-routersolicit", 10),
    ("icmp-timxceed", 11),
    ("icmp-paramprob", 12),
    ("icmp-tstamp", 13),
    ("icmp-tstampreply", 14),
    ("icmp-ireq", 15),
    ("icmp-ireqreply", 16),
    ("icmp-maskreq", 17),
    ("icmp-maskreply", 18),
    ("icmp6type", 0),
    ("icmp6code", 1),
    ("icmp6-destinationunreach", 1),
    ("icmp6-packettoobig", 2),
    ("icmp6-timeexceeded", 3),
    ("icmp6-parameterproblem", 4),
    ("icmp6-echo", 128),
    ("icmp6-echoreply", 129),
    ("icmp6-multicastlistenerquery", 130),
    ("icmp6-multicastlistenerreportv1", 131),
    ("icmp6-multicastlistenerdone", 132),
    ("icmp6-routersolicit", 133),
    ("icmp6-routeradvert", 134),
    ("icmp6-neighborsolicit", 135),
    ("icmp6-neighboradvert", 136),
    ("icmp6-redirect", 137),
    ("icmp6-routerrenum", 138),
    ("icmp6-nodeinformationquery", 139),
    ("icmp6-nodeinformationresponse", 140),
    ("icmp6-ineighbordiscoverysolicit", 141),
    ("icmp6-ineighbordiscoveryadvert", 142),
    ("icmp6-multicastlistenerreportv2", 143),
    ("icmp6-homeagentdiscoveryrequest", 144),
    ("icmp6-homeagentdiscoveryreply", 145),
    ("icmp6-mobileprefixsolicit", 146),
    ("icmp6-mobileprefixadvert", 147),
    ("icmp6-certpathsolicit", 148),
    ("icmp6-certpathadvert", 149),
    ("icmp6-multicastrouteradvert", 151),
    ("icmp6-multicastroutersolicit", 152),
    ("icmp6-multicastrouterterm", 153),
    ("tcpflags", 13),
    ("tcp-fin", 1),
    ("tcp-syn", 2),
    ("tcp-rst", 4),
    ("tcp-push", 8),
    ("tcp-ack", 16),
    ("tcp-urg", 32),
    ("tcp-ece", 64),
    ("tcp-cwr", 128),
];
/// The longer ones first.
const SIGNS: &[(&str, &str)] = &[
    ("&&", "and"),
    ("||", "or"),
    ("!=", "!="),
    ("==", "="),
    (">=", ">="),
    ("<=", "<="),
    (">>", ">>"),
    ("<<", "<<"),
    ("!", "not"),
    ("=", "="),
    (">", ">"),
    ("<", "<"),
    ("(", "("),
    (")", ")"),
    ("[", "["),
    ("]", "]"),
    (":", ":"),
    ("/", "/"),
    ("+", "+"),
    ("-", "-"),
    ("*", "*"),
    ("%", "%"),
    ("&", "&"),
    ("|", "|"),
    ("^", "^"),
];

pub const SYNTAX: &str = "can't parse filter expression: syntax error";

/// The next word, and how long it is. Of all that could start here, it is the longest.
pub fn next(text: &str) -> Result<(Token, usize), String> {
    let bare = text.trim_start_matches([' ', '\t', '\n', '\r']);
    let blank = text.len() - bare.len();
    let (token, length) = word(bare)?;
    Ok((token, blank + length))
}

fn word(text: &str) -> Result<(Token, usize), String> {
    let Some(first) = text.chars().next() else {
        return Ok((Token::End, 0));
    };
    if let Some(name) = text.strip_prefix('\\') {
        // What a backslash comes before is a name, though it be a word of the language.
        let length = name
            .find([' ', '!', '(', ')', '\n', '\t'])
            .unwrap_or(name.len());
        if length == 0 {
            return Err(SYNTAX.into());
        }
        return Ok((Token::Name(name[..length].into()), 1 + length));
    }
    if let Some(station) = text.strip_prefix('$') {
        let length = digits(station, 16).min(2);
        if length > 0 {
            return Ok((Token::Station, 1 + length));
        }
    }
    if first.is_ascii_alphanumeric() || first == ':' {
        if let Some(found) = long_word(text)? {
            return Ok(found);
        }
    }
    for &(sign, means) in SIGNS {
        if text.starts_with(sign) {
            let token = match means {
                "and" | "or" | "not" => Token::Word(means),
                _ => Token::Sign(means),
            };
            return Ok((token, sign.len()));
        }
    }
    Err(SYNTAX.into())
}

fn digits(text: &str, radix: u32) -> usize {
    text.find(|c: char| !c.is_digit(radix))
        .unwrap_or(text.len())
}

fn long_word(text: &str) -> Result<Option<(Token, usize)>, String> {
    let name = {
        let end = text
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
            .unwrap_or(text.len());
        text[..end].trim_end_matches(['-', '_']).len()
    };
    let mac = mac(text);
    let six = six(text);
    let dotted = dotted(text);
    let number = if text.starts_with("0x") || text.starts_with("0X") {
        match digits(&text[2..], 16) {
            0 => 1,
            n => 2 + n,
        }
    } else {
        digits(text, 10)
    };
    let wrong = wrong_mac(text);
    let mac_length = mac.map_or(0, |(_, n)| n);
    let six_length = six.map_or(0, |(_, n)| n);
    let longest = [name, mac_length, six_length, dotted, number, wrong]
        .into_iter()
        .max()
        .unwrap_or(0);
    if longest == 0 {
        return Ok(None);
    }
    let found = &text[..longest];
    let token = if let Some((mac, _)) = mac.filter(|(_, n)| *n == longest) {
        Token::Mac(mac)
    } else if let Some((six, _)) = six.filter(|(_, n)| *n == longest) {
        Token::Six(six, found.into())
    } else if wrong == longest {
        return Err(format!("bogus ethernet address {found}"));
    } else if dotted == longest {
        Token::Dotted(found.into())
    } else if number == longest {
        Token::Number(value(found)?)
    } else {
        let plain = OTHERS.iter().find(|(other, _)| *other == found);
        let plain = plain.map_or(found, |(_, word)| word);
        if let Ok(at) = WORDS.binary_search(&plain) {
            Token::Word(WORDS[at])
        } else if let Some((_, k)) = NUMBERS.iter().find(|(name, _)| *name == found) {
            Token::Number(*k)
        } else {
            Token::Name(found.into())
        }
    };
    Ok(Some((token, longest)))
}

/// A number as C writes it: in tens, in eights after a 0, or in sixteens after 0x.
fn value(text: &str) -> Result<u32, String> {
    let (digits, radix) = if let Some(hex) = text.strip_prefix("0x").or(text.strip_prefix("0X")) {
        (hex, 16)
    } else if text.len() > 1 && text.starts_with('0') {
        if text.contains(['8', '9']) {
            return Err(format!("number {text} contains non-octal digit"));
        }
        (text, 8)
    } else {
        (text, 10)
    };
    u32::from_str_radix(digits, radix).map_err(|_| format!("number {text} overflows 32 bits"))
}

fn dotted(text: &str) -> usize {
    let mut end = 0;
    let mut parts = 0;
    let mut at = 0;
    while parts < 4 {
        let n = digits(&text[at..], 10);
        if n == 0 {
            break;
        }
        at += n;
        parts += 1;
        end = at;
        if !text[at..].starts_with('.') {
            break;
        }
        at += 1;
    }
    if parts < 2 {
        0
    } else {
        end
    }
}

fn six(text: &str) -> Option<(Ipv6Addr, usize)> {
    let end = text
        .find(|c: char| !(c.is_ascii_hexdigit() || matches!(c, ':' | '.')))
        .unwrap_or(text.len())
        .min(45);
    let end = (2..=end)
        .rev()
        .find(|&n| text[..n].contains(':') && text[..n].parse::<Ipv6Addr>().is_ok())?;
    Some((text[..end].parse().ok()?, end))
}

/// An Ethernet address in one of the ways that people write them.
fn mac(text: &str) -> Option<([u8; 6], usize)> {
    let twelve = digits(text, 16);
    if twelve == 12 {
        let number = u64::from_str_radix(&text[..12], 16).ok()?;
        return Some((number.to_be_bytes()[2..].try_into().ok()?, 12));
    }
    // Three groups of four.
    if text.len() >= 14 && text.is_char_boundary(14) {
        let groups: Vec<&str> = text[..14].split('.').collect();
        if groups.len() == 3 && groups.iter().all(|g| g.len() == 4 && digits(g, 16) == 4) {
            let number = u64::from_str_radix(&groups.concat(), 16).ok()?;
            return Some((number.to_be_bytes()[2..].try_into().ok()?, 14));
        }
    }
    let mut mac = [0; 6];
    let mark = text[twelve..]
        .chars()
        .next()
        .filter(|c| ":-.".contains(*c))?;
    let mut at = 0;
    for (n, byte) in mac.iter_mut().enumerate() {
        if n > 0 {
            if !text[at..].starts_with(mark) {
                return None;
            }
            at += 1;
        }
        let length = digits(&text[at..], 16).min(2);
        *byte = u8::from_str_radix(&text[at..at + length], 16).ok()?;
        at += length;
    }
    Some((mac, at))
}

/// Two or more bytes that each have a colon after them, and that are no address.
fn wrong_mac(text: &str) -> usize {
    let mut at = 0;
    let mut parts = 0;
    loop {
        let n = digits(&text[at..], 16).min(2);
        let colons = text[at + n..].bytes().take_while(|b| *b == b':').count();
        if n == 0 || colons == 0 {
            break;
        }
        at += n + colons;
        parts += 1;
    }
    if parts < 2 {
        0
    } else {
        at
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_can_be_found() {
        assert!(WORDS.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn the_longest_word_wins() {
        let first = |text| next(text).map(|(token, _)| token);
        assert_eq!(first("ip[0]"), Ok(Token::Word("ip")));
        assert_eq!(first("ipv6"), Ok(Token::Name("ipv6".into())));
        assert_eq!(first(" 80-81"), Ok(Token::Name("80-81".into())));
        assert_eq!(first("10.1/16"), Ok(Token::Dotted("10.1".into())));
        assert_eq!(first("010=8"), Ok(Token::Number(8)));
        assert_eq!(
            first("a-b-c-d-e-f"),
            Ok(Token::Mac([10, 11, 12, 13, 14, 15]))
        );
        assert!(matches!(first("fe80::1 or"), Ok(Token::Six(..))));
        assert_eq!(first("1:2:3:4:5:6"), Ok(Token::Mac([1, 2, 3, 4, 5, 6])));
        assert!(first("01:02:03").is_err());
        assert_eq!(first(":2]"), Ok(Token::Sign(":")));
        assert_eq!(first(r"\tcp"), Ok(Token::Name("tcp".into())));
    }
}
