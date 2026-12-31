//! Rules made by the thousand from parts that say something about each other. Each one is compiled,
//! listed, and compiled again from the list, as text and as JSON, and must be the same steps.
use crate::ast::*;
use crate::change::Changer;
use crate::damage::next;
use crate::elems::Item;
use crate::kernel::State;
use crate::kx::{Bits, Kx};
use crate::parse::{Parser, Source};
use crate::proto::family_word;
use crate::types::Shown;
use crate::{import, list};

/// What the rules name.
const SETS: &str = "
	set ports { type inet_service; flags interval; elements = { 22, 80-90 }; }
	set protocols { type inet_proto; elements = { tcp, udp }; }
	set marks { type mark; elements = { 1, 0x100 }; }
	set codes { type dscp; elements = { cs1, af11 }; }
	map verdicts { type mark : verdict; elements = { 1 : accept, 2 : drop }; }
	map numbers { type inet_service : mark; elements = { 22 : 1, 80 : 2 }; }
	chain other { }
";
const FAMILIES: &[u8] = &[2, 10, 1, 7, 5];

/// The parts of a rule, those that ask something and those that change something.
const PARTS: &[&str] = &[
    "meta l4proto tcp", "meta l4proto udp", "meta l4proto icmp", "meta l4proto { tcp, udp }", "meta l4proto != udp",
    "meta l4proto @protocols", "meta l4proto != @protocols", "meta l4proto 6-17", "meta l4proto vmap { tcp : continue, udp : drop }",
    "ip protocol tcp", "ip protocol { tcp, udp }", "ip6 nexthdr tcp", "ip6 nexthdr { tcp, udp }", "ip protocol > 50",
    "tcp dport 22", "tcp dport { 22, 443 }", "tcp dport @ports", "tcp dport != 22", "tcp dport >> 4 == 1", "tcp sport & 0xff00 == 0x1f00",
    "tcp flags syn", "tcp flags & (syn | ack) == syn", "tcp flags & 3 != 0", "udp sport 53", "udp length > 100", "th dport 53", "tcp sport 6 tcp dport 5",
    "ip dscp cs1", "ip dscp { 8-15, 48-63 }", "ip dscp << 1 == 6", "ip dscp << 1 & 63 != 0", "ip dscp & 0x38 == { 8, 16 }", "ip dscp @codes",
    "ip dscp >> 1 == 1", "ip dscp vmap { cs1 : accept, cs2 : drop }", "ip6 dscp cs1", "ip6 dscp << 1 == 6", "ip6 dscp >> 1 == 1", "ip6 dscp { cs1, 32-63 }",
    "ip6 dscp ^ 1 == 3", "ip6 flowlabel & 0x3fff { 1, 1024 }", "ip ttl << 1 == 6", "ip version 4", "ip hdrlength << 2 > 20",
    "ip saddr 10.0.0.0/8", "ip saddr & 0.0.0.255 == 0.0.0.5", "ip saddr { 192.0.2.1, 198.51.100.0/24 }", "ip6 saddr 2001:db8::/32", "ip saddr != 192.0.2.1", "ip saddr . tcp dport { 192.0.2.1 . 22 }",
    "@th,0,32 & 0xffff0000 < 1024", "@th,0,16 22", "@th,16,16 & 0xff == 5", "@nh,8,8 & 0xfc == 4", "@nh,72,8 6", "@nh,48,8 6", "@ll,0,48 1", "@ll,96,16 0x0800", "@th,4,4 { 2, 5-7 }",
    "icmp type 8", "icmp type { echo-request, echo-reply }", "icmp type != 8", "icmp id 42", "icmp code 0", "icmpv6 type echo-request", "icmpv6 id 5", "icmpv6 mtu 1280",
    "ct status >> 1 & 1 != 0", "ct status dnat", "ct status & (snat | dnat) != 0", "ct status != snat", "ct status { snat, dnat }", "ct state new", "ct state { new, related }", "ct state new,related", "ct state != established", "ct original ip saddr 192.0.2.1",
    "meta mark 1", "meta mark >> 8 & 0xff == 3", "meta mark << 1 == 2", "meta mark & 0xff != 0", "meta mark @marks", "meta mark and 0xffffffff == 5", "meta mark vmap { 1 : accept, 2 : drop }", "meta mark vmap @verdicts",
    "ether type 8021q", "ether type 8021ad", "ether type { 8021q, 8021ad }", "ether type ip", "ether type ip6", "ether type != ip", "ether type { ip, ip6 }", "vlan type 8021q", "vlan type ip", "vlan type { ip, ip6 }",
    "vlan id 100", "vlan id { 100, 200 }", "vlan pcp 3", "vlan id << 1 == 4", "ether saddr 00:11:22:33:44:55", "arp operation request",
    "meta protocol ip", "meta protocol ip6", "meta protocol { ip, arp }", "meta protocol != ip", "meta nfproto ipv4", "meta nfproto { ipv4, ipv6 }", "iifname \"eth*\"", "iifname { \"a b\", \"c\" }", "meta length 100-200",
    "exthdr hbh exists", "exthdr frag missing", "frag frag-off 1", "tcp option maxseg exists", "tcp option maxseg size > 500", "tcp option @2,0,8 2", "ip option ra 1", "fib saddr . iif oif missing", "fib saddr . iif oif exists",
    // What is written says nothing of what was there.
    "icmp type set 3", "icmp code set 1", "icmpv6 type set 1", "ip dscp set cs1", "ip ttl set 5", "ip protocol set 17", "ip saddr set 192.0.2.9", "ip6 dscp set cs1", "ip6 nexthdr set 6",
    "ether type set ip", "ether saddr set 00:11:22:33:44:55", "vlan id set 5", "vlan type set ip6", "tcp dport set 80", "udp sport set 80", "th dport set 80", "@th,0,16 set 5", "@nh,72,8 set 17", "@ll,96,16 set 0x86dd",
    "meta mark set 5", "meta mark set ip dscp << 2", "meta mark set meta mark & 0xff | 0x100", "ct mark set meta mark", "meta mark set ct mark >> 8 & 0xff", "meta mark set tcp dport map { 22 : 1, 80 : 2 }", "meta mark set tcp dport map @numbers",
    "tcp option maxseg size set 1360", "meta priority set 1:2", "counter", "log prefix \"a: \"", "limit rate 5/second", "last", "queue flags bypass to 1",
];
const ENDS: &[&str] = &["accept", "drop", "reject", "reject with tcp reset", "reject with icmp port-unreachable", "reject with icmpv6 no-route", "reject with icmpx port-unreachable", "reject with icmpx admin-prohibited", "jump other", "counter"];

/// The ruleset that some commands make, if all of them are possible.
pub fn made(commands: &[Command]) -> Option<State> {
    let mut state = State::new();
    let mut changer = Changer::new(&mut state, false, false);
    changer.look(commands);
    commands.iter().for_each(|c| changer.command(c));
    changer.settle_all();
    let is_all = changer.troubles.is_empty() && changer.late.is_empty();
    is_all.then_some(state)
}
fn from_text(text: &str) -> Option<State> {
    let mut parser = Parser::new(Vec::new());
    parser.add(Source { name: "x".into(), text: text.as_bytes().to_vec(), from: None, is_command: false });
    parser.run();
    if !parser.troubles.is_empty() || !parser.late.is_empty() {
        return None;
    }
    made(&parser.commands)
}

/// The steps of the rule, with the elements of its unnamed sets in place of their names.
fn steps(state: &State) -> Vec<String> {
    let table = &state.tables[0];
    let inside = |name: &str| {
        let set = table.sets.iter().find(|s| s.name == name && s.flags & ANONYMOUS != 0);
        set.map_or_else(|| name.to_string(), |set| {
            let show = |i: &Item| format!("{:?} {:?} {} {:?}", i.key, i.end, i.flags, i.data);
            let mut items: Vec<_> = set.items.iter().map(show).collect();
            items.sort();
            format!("{:?} {items:?}", (set.flags, set.is_map, set.key_len()))
        })
    };
    let is_idle = |k: &Kx| matches!(k, Kx::Bitwise { bits: Bits::Mask(and, xor), .. } if and.iter().all(|b| *b == 255) && xor.iter().all(|b| *b == 0));
    let rules = table.chains.iter().filter(|c| c.name == "c").flat_map(|c| &c.raw);
    rules
        .flat_map(|r| &r.steps)
        .filter(|k| !is_idle(k))
        .map(|k| match k {
            Kx::Lookup { set, reg, dreg, not, .. } => format!("{:?} in {}", (reg, dreg, not), inside(set)),
            k => format!("{k:?}"),
        })
        .collect()
}

/// List a rule and compile the list again: whether the rule was one at all, or what is wrong.
fn trip(family: u8, rule: &str, how: Shown) -> std::result::Result<bool, String> {
    let text = format!("table {} t {{{SETS}\tchain c {{\n\t\t{rule}\n\t}}\n}}\n", family_word(family));
    let Some(first) = from_text(&text) else { return Ok(false) };
    let held = steps(&first);
    let path = Path::default();
    let listed = list::show(&first, how, Verb::List, What::Ruleset, &path);
    let wrong = |what: &str, text: &str| {
        let text = text.split_once("chain c {").or(text.split_once("\"expr\"")).map_or(text, |t| t.1);
        format!("{} {rule}\n  {what}: {}\n", family_word(family), text.trim())
    };
    let again = from_text(&listed).ok_or_else(|| wrong("not read back", &listed))?;
    if steps(&again) != held {
        return Err(wrong("another rule", &listed));
    }
    let json = list::json(&first, how, Verb::List, What::Ruleset, &path);
    let commands = import::commands(json.as_bytes()).and_then(|c| c.ok());
    let again = commands.and_then(|c| made(&c)).ok_or_else(|| wrong("not read back", &json))?;
    if steps(&again) != held {
        return Err(wrong("another rule", &json));
    }
    if first.lost.get() == 0 { Ok(true) } else { Err(wrong("marked", &listed)) }
}

#[test]
fn every_list_makes_the_same_rules_again() {
    let mut seed = 0x6a09_e667_f3bc_c908;
    let (mut count, mut troubles) = (0, Vec::new());
    for round in 0..3_000 {
        let family = FAMILIES[next(&mut seed) % FAMILIES.len()];
        let mut parts: Vec<&str> = (0..next(&mut seed) % 4 + 1).map(|_| PARTS[next(&mut seed) % PARTS.len()]).collect();
        parts.push(ENDS[next(&mut seed) % ENDS.len()]);
        let numeric = round % 4 == 0;
        match trip(family, &parts.join(" "), Shown { numeric, numeric_protocol: numeric, ..Shown::default() }) {
            Ok(is_rule) => count += usize::from(is_rule),
            Err(trouble) => troubles.push(trouble),
        }
    }
    assert!(troubles.is_empty(), "{} of {count}:\n{}", troubles.len(), troubles[..troubles.len().min(12)].concat());
    // The others ask for two things that no packet is at once.
    assert!(count > 1500, "{count}");
}

/// The listed rule, or nothing if it is refused.
fn listed(family: u8, rule: &str) -> Option<String> {
    if !trip(family, rule, Shown::default()).unwrap() {
        return None;
    }
    let state = from_text(&format!("table {} t {{{SETS}\tchain c {{\n\t\t{rule}\n\t}}\n}}\n", family_word(family)))?;
    let text = list::show(&state, Shown::default(), Verb::List, What::Ruleset, &Path::default());
    let (_, rule) = text.split_once("\tchain c {\n\t\t")?;
    Some(rule.split_once("\n\t}")?.0.to_string())
}

#[test]
fn a_list_leaves_out_only_what_it_says_in_other_words() {
    let same = |family, rule| assert_eq!(listed(family, rule).as_deref(), Some(rule));
    // A mask after a shift, a mask of raw bytes, and bits that were moved.
    same(2, "ip dscp << 1 & 0x3f != cs0 accept");
    same(2, "@th,0,32 & 0xffff0000 < 0x400 accept");
    same(2, "ct status >> 1 & 0x1 != 0x0 drop");
    // A check before a map of verdicts, and a tag behind a tag.
    same(1, "meta l4proto tcp meta mark vmap { 0x00000001 : accept } meta l4proto tcp reject with tcp reset");
    same(7, "ether type 8021ad vlan type 8021q vlan id 100 accept");
    // Every value of a list says that there is a tag, and no named set says anything.
    same(7, "ether type { 8021q, 8021ad } vlan id 100 accept");
    same(1, "meta l4proto @protocols meta l4proto tcp tcp dport 443 accept");
    assert_eq!(listed(1, "meta l4proto != @protocols tcp dport 443 accept").as_deref(), Some("meta l4proto != @protocols meta l4proto tcp tcp dport 443 accept"));
    // A type that was written is not the one that was compared, and another field changes nothing.
    assert_eq!(listed(1, "icmp type 8 icmp type set 3 icmp id 42 accept").as_deref(), Some("icmp type echo-request icmp type set destination-unreachable icmp type { echo-reply, echo-request } icmp id 42 accept"));
    same(1, "tcp dport 22 ip dscp set cs1 reject with tcp reset");
}

#[test]
fn json_keeps_the_milliseconds_that_an_element_has_left() {
    let listed = |left: &str| {
        let text = format!("table ip t {{ set s {{ type ipv4_addr; timeout 1d; elements = {{ 192.0.2.1 expires {left} }}; }}\n}}\n");
        let json = list::json(&from_text(&text).unwrap(), Shown::default(), Verb::List, What::Ruleset, &Path::default());
        let again = made(&import::commands(json.as_bytes()).unwrap().unwrap()).unwrap();
        (json, again.tables[0].sets[0].items[0].expires)
    };
    let (json, again) = listed("1500ms");
    assert!(json.contains(r#""expires": 1, "expires_ms": 1500"#), "{json}");
    assert_eq!(again, Some(1500));
    let (json, again) = listed("2s");
    assert!(json.contains(r#""expires": 2}"#), "{json}");
    assert_eq!(again, Some(2000));
}

#[test]
fn a_shifted_value_is_not_looked_up_in_a_narrower_set() {
    for (rule, is_possible) in [("ip dscp @codes accept", true), ("ip dscp << 1 @codes accept", false), ("tcp dport << 1 @ports accept", true), ("ip dscp >> 1 @codes accept", true)] {
        assert_eq!(listed(2, rule).is_some(), is_possible, "{rule}");
    }
}
