//! Damaged answers of the kernel and damaged texts by the thousand. Nothing may panic, whatever a
//! message says of its own lengths and kinds.
use crate::ast::{Path, Verb, What};
use crate::change::Changer;
use crate::event::Teller;
use crate::kernel::{self, State};
use crate::parse::{Parser, Source};
use crate::types::Shown;
use crate::wire::{Message, Messages};
use crate::{debug, import, kx, list};
use bu_json::Json;

/// The next number of a simple series that looks random.
pub fn next(seed: &mut u64) -> usize {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    (*seed >> 20) as usize
}

/// A file of one of the suite's fixtures.
fn file(fixture: &str, path: &str) -> String {
    let place = format!("{}/suite/fixtures/{fixture}.json", env!("CARGO_MANIFEST_DIR"));
    let Ok(Json::Object(all)) = Json::parse(&std::fs::read_to_string(place).unwrap()) else { panic!("{fixture}") };
    let Some(Json::Array(entries)) = all.get("entries") else { panic!("{fixture}: no entries") };
    for entry in entries {
        let Json::Object(entry) = entry else { continue };
        if let (Some(Json::String(found)), Some(Json::String(text))) = (entry.get("path"), entry.get("text")) {
            if found == path {
                return text.clone();
            }
        }
    }
    panic!("{fixture}: no {path}")
}
/// The messages that the kernel answered with, in one recorded network.
fn answers(fixture: &str) -> Vec<Vec<u8>> {
    let byte = |pair: &[u8]| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap();
    let text = file(fixture, "kernel");
    text.lines().filter_map(|l| l.strip_prefix("< ")).map(|l| l.as_bytes().chunks(2).map(byte).collect()).collect()
}

/// Change some bytes, mostly those that say how long something is or what it is.
fn damage(bytes: &mut Vec<u8>, seed: &mut u64) {
    for _ in 0..next(seed) % 4 + 1 {
        let len = bytes.len();
        if len < 24 {
            return;
        }
        let at = 20 + next(seed) % (len - 20);
        match next(seed) % 6 {
            0 => bytes[at] = next(seed) as u8,
            1 => bytes[at] ^= 1 << (next(seed) % 8),
            2 => bytes[at & !3] = [0, 1, 3, 4, 5, 255][next(seed) % 6],
            3 => bytes[((at & !3) + 2).min(len - 1)] = next(seed) as u8 % 32,
            4 => bytes.truncate(at),
            _ => {
                let from = 20 + next(seed) % (len - 20);
                let n = (next(seed) % 32).min(len - at.max(from));
                bytes.copy_within(from..from + n, at);
            }
        }
    }
    let len = bytes.len() as u32;
    bytes[..4].copy_from_slice(&len.to_ne_bytes());
}

fn show(state: &State) {
    let path = Path::default();
    for how in [Shown::default(), Shown { numeric: true, numeric_time: true, handles: true, ..Shown::default() }] {
        let _ = list::show(state, how, Verb::List, What::Ruleset, &path);
        let _ = list::json(state, how, Verb::List, What::Ruleset, &path);
    }
    let _ = debug::held(&state.tables);
}

#[test]
fn damaged_answers_are_read_and_shown() {
    let mut seed = 0x9e37_79b9_7f4a_7c15;
    for fixture in ["objects", "rulesets-listed", "rules-listed", "random-1", "random-2", "random-3"] {
        let whole = answers(fixture);
        assert!(whole.len() > 5, "{fixture}");
        for round in 0..60 {
            let mut state = State::new();
            for one in &whole {
                let mut bytes = one.clone();
                // The first round shows that the messages are the right ones.
                if round > 0 && next(&mut seed) % 4 == 0 {
                    damage(&mut bytes, &mut seed);
                }
                for message in Messages(&bytes) {
                    take(&mut state, &message);
                }
            }
            assert!(round > 0 || state.tables.iter().any(|t| !t.chains.is_empty() || !t.sets.is_empty()), "{fixture}");
            show(&state);
        }
        // The same as events, which are shown one by one.
        for round in 0..20 {
            let mut state = State::new();
            let mut teller = Teller::new(&mut state, Shown::default(), false, round % 2 == 1);
            for one in &whole {
                let mut bytes = one.clone();
                if next(&mut seed) % 3 == 0 {
                    damage(&mut bytes, &mut seed);
                }
                Messages(&bytes).for_each(|m| teller.take(&m));
            }
            teller.flush();
            let _ = teller.take_text();
        }
    }
}
fn take(state: &mut State, message: &Message) {
    let body = message.body;
    match message.kind & 0xff {
        kernel::NEW_TABLE => state.tables.push(kernel::table(body)),
        kernel::NEW_CHAIN => {
            let (family, name, chain) = kernel::chain(body);
            state.table_mut(family, &name).into_iter().for_each(|t| t.chains.push(chain.clone()));
        }
        kernel::NEW_SET => {
            let (family, name, set) = kernel::set(body);
            state.table_mut(family, &name).into_iter().for_each(|t| t.sets.push(set.clone()));
        }
        kernel::NEW_ELEMENTS => {
            let (family, name, set, items) = kernel::elements(body);
            let set = state.table_mut(family, &name).and_then(|t| t.sets.iter_mut().find(|s| s.name == set));
            set.into_iter().for_each(|s| s.items.extend(items.iter().cloned()));
        }
        kernel::NEW_OBJECT => {
            let (family, name, object) = kernel::object(body);
            state.table_mut(family, &name).into_iter().for_each(|t| t.objects.push(object.clone()));
        }
        kernel::NEW_FLOWTABLE => {
            let (family, name, flowtable) = kernel::flowtable(body);
            state.table_mut(family, &name).into_iter().for_each(|t| t.flowtables.push(flowtable.clone()));
        }
        kernel::NEW_RULE => state.put_rule(body),
        _ => {}
    }
}

/// Read a text and work out what would go to the kernel.
fn work(text: &[u8]) -> usize {
    let mut parser = Parser::new(Vec::new());
    parser.add(Source { name: "x".into(), text: text.to_vec(), from: None, is_command: false });
    parser.run();
    let mut state = State::new();
    let mut changer = Changer::new(&mut state, false, false);
    changer.look(&parser.commands);
    parser.commands.iter().for_each(|c| changer.command(c));
    changer.settle_all();
    let _ = debug::text(changer.batch.bytes());
    parser.commands.len()
}

#[test]
fn damaged_texts_are_read() {
    let mut seed = 0x2545_f491_4f6c_dd1d;
    let words = ["{", "}", "\"", ";", ",", "-", ".", "/", "&", "|", "<<", ">>", "!=", "@", "$", "\\", "#", "*", "map", "vmap",
        "set", "0xffffffffffffffffffffffffffffffffffff", "4294967296", "18446744073709551616", "-1", "::", "1.2.3.4/33",
        "@th,0,4294967295", "@nh,4294967295,1", "\u{0}", "\u{ff}", "timeout", "elements", "=", "include", "define"];
    for name in ["rules-inet1", "rules-inet2", "rules-inet3", "rules-bridge", "rules-ip6", "rules-netdev", "rules-dnat"] {
        let whole = file("rules", &format!("{name}.nft"));
        assert!(work(whole.as_bytes()) > 0, "{name}");
        let (head, rules) = whole.split_at(whole.find("\tchain c {").unwrap());
        let rules: Vec<&str> = rules.lines().collect();
        for _ in 0..400 {
            // Some rules at a time, because reading ends after ten mistakes.
            let from = 2 + next(&mut seed) % (rules.len() - 5);
            let mut text = [head, "\tchain c {\n\t\ttype filter hook input priority 0;\n", &rules[from..from + 3].join("\n"), "\n}\n}\n"].concat().into_bytes();
            let start = head.len();
            for _ in 0..next(&mut seed) % 3 + 1 {
                let at = start + next(&mut seed) % (text.len() - start);
                let to = (at + next(&mut seed) % 6).min(text.len());
                match next(&mut seed) % 3 {
                    0 => drop(text.drain(at..to)),
                    1 => text[at] = next(&mut seed) as u8,
                    _ => drop(text.splice(at..at, words[next(&mut seed) % words.len()].bytes())),
                }
            }
            work(&text);
        }
    }
}

#[test]
fn damaged_json_is_read() {
    let mut seed = 0x1234_5678_9abc_def1;
    let whole = file("change-json-in", "rules.json").into_bytes();
    assert!(matches!(import::commands(&whole), Some(Ok(c)) if c.len() == 5));
    for _ in 0..4000 {
        let mut text = whole.clone();
        for _ in 0..next(&mut seed) % 3 + 1 {
            let at = next(&mut seed) % text.len();
            let to = (at + next(&mut seed) % 12).min(text.len());
            match next(&mut seed) % 3 {
                0 => drop(text.drain(at..to)),
                1 => text[at] = b"{}[]\",:0179-ae"[next(&mut seed) % 14],
                _ => drop(text.splice(at..at, *b"[{\"a\":1}]")),
            }
        }
        if let Some(Ok(commands)) = import::commands(&text) {
            let mut state = State::new();
            let mut changer = Changer::new(&mut state, false, false);
            commands.iter().for_each(|c| changer.command(c));
            changer.settle_all();
        }
    }
}

#[test]
fn deep_nesting_ends_with_a_mistake() {
    // As much stack as the program has: that of a test is a quarter of it.
    let deep = std::thread::Builder::new().stack_size(8 << 20).spawn(read_deep_ones).unwrap();
    assert!(deep.join().is_ok());
}
fn read_deep_ones() {
    for text in ["{".repeat(100_000), "add rule ip t c ".to_owned() + &"ip saddr { ".repeat(50_000), "add rule t c ".to_owned() + &"(".repeat(100_000)] {
        work(text.as_bytes());
    }
    for text in ["add rule t c mark ".to_owned() + &"1 | ".repeat(100_000) + "1", "add rule t c ".to_owned() + &"jump { ".repeat(50_000)] {
        work(text.as_bytes());
    }
    // A step in a step of a message, deeper than any kernel puts them.
    let mut inside = Vec::new();
    while inside.len() < 65_000 {
        // The attribute 5 of `inner` is a step, with its name and its attributes.
        for (kind, name) in [(5u16, None), (2, Some(b"inner\0\0\0"))] {
            let len = (inside.len() + 4) as u16;
            inside.splice(0..0, [len.to_ne_bytes(), (kind | 0x8000).to_ne_bytes()].concat());
            if let Some(name) = name {
                inside.splice(0..0, [&10u16.to_ne_bytes()[..], &1u16.to_ne_bytes(), name].concat());
            }
        }
    }
    let _ = kx::list(crate::wire::Reader(&inside));
}
