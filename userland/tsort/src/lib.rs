//! tsort(1) — order items by their dependencies.
#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::process::ExitCode;
const HELP: &str = r#"Usage: tsort [FILE]
Read pairs of words from FILE or standard input. Print each word once,
before its successors. A repeated word in a pair declares a single item.
Report loops on standard error and continue with the remaining edges.
  --help  Show usage    --version  Show release
"#;
const OPTIONS: &[Spec] = &[
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let diag = Diagnostics("tsort");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 1),
    };
    for o in &parsed.options {
        match o.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }

    if let Some(extra) = parsed.operands.get(1) {
        return diag.usage(format_args!("extra operand {}", bu_quote::locale(extra)), 1);
    }
    let path = parsed.operands.first().copied().unwrap_or(OsStr::new("-"));
    let mut data = Vec::new();
    let name = bu_diag::input_name(path);
    let reading = format!("{name}: read error");
    let mut input = match bu_io::input(path) {
        Ok(input) => input,
        Err(e) if path == "-" => return diag.error(bu_diag::labeled(reading, e), 1),
        Err(e) => return diag.error(bu_diag::labeled(name, e), 1),
    };
    if let Err(e) = input.read_to_end(&mut data) {
        return diag.error(bu_diag::labeled(reading, e), 1);
    }
    let mut numbers = HashMap::<&[u8], usize>::new();
    let mut graph = Vec::<Node>::new();
    let mut number = |word, graph: &mut Vec<Node>| {
        *numbers.entry(word).or_insert_with(|| {
            graph.push(Node::default());
            graph.len() - 1
        })
    };
    let mut words = data
        .split(|b| matches!(b, b' ' | b'\t' | b'\n'))
        .filter(|s| !s.is_empty());
    while let Some(a) = words.next() {
        let Some(b) = words.next() else {
            return diag.error(
                format_args!(
                    "{}: input contains an odd number of tokens",
                    bu_diag::input_name(path)
                ),
                1,
            );
        };
        let from = number(a, &mut graph);
        if a != b {
            let to = number(b, &mut graph);
            graph[to].incoming += 1;
            graph[from].next.push(to);
        }
    }
    // What nothing holds back comes in the order of the names, and so does the choice of a loop.
    let mut names: Vec<(&[u8], usize)> = numbers.into_iter().collect();
    names.sort_unstable();
    let mut words = vec![&b""[..]; names.len()];
    for &(word, i) in &names {
        words[i] = word;
    }
    let mut ready: VecDeque<_> = names.iter().map(|&(_, i)| i).collect();
    ready.retain(|&i| graph[i].incoming == 0);
    let mut waiting = names.iter().map(|&(_, i)| i).peekable();
    // The words that hold back each one, by their places in the order of the names, once
    // there is a loop.
    let mut holders: Vec<Vec<usize>> = Vec::new();
    let mut places = vec![0; names.len()];
    let mut failed = false;
    let result = bu_diag::stdout(|out| {
        loop {
            while let Some(i) = ready.pop_front() {
                graph[i].done = true;
                out.write_all(words[i])?;
                out.write_all(b"\n")?;
                for to in std::mem::take(&mut graph[i].next).into_iter().rev() {
                    graph[to].incoming -= 1;
                    if graph[to].incoming == 0 {
                        ready.push_back(to);
                    }
                }
            }
            while waiting.next_if(|&i| graph[i].done).is_some() {}
            let Some(&first) = waiting.peek() else {
                return Ok(());
            };
            failed = true;
            if holders.is_empty() {
                holders.resize_with(graph.len(), Vec::new);
                for (place, &(_, i)) in names.iter().enumerate() {
                    for &to in &graph[i].next {
                        holders[to].push(place);
                    }
                    places[i] = place;
                }
            }
            // Something holds back every word that is left. From the first one, go to the next
            // in the order of the names that holds it back, which starts over after the last
            // name, and from there again, until one comes for the second time.
            let mut held = HashMap::new();
            let mut at = first;
            let from = loop {
                let after = |&place: &usize| (place + names.len() - places[at] - 1) % names.len();
                holders[at].retain(|&place| !graph[names[place].1].done);
                let next = holders[at].iter().copied().min_by_key(after);
                // No word can wait for nothing here.
                let Some(next) = next.map(|place| names[place].1) else {
                    return Ok(());
                };
                if held.contains_key(&next) {
                    break next;
                }
                held.insert(next, at);
                at = next;
            };
            out.flush()?;
            diag.error(
                format_args!("{}: input contains a loop:", bu_diag::input_name(path)),
                1,
            );
            let mut err = std::io::stderr().lock();
            let mut shown = at;
            loop {
                err.write_all(b"tsort: ")?;
                err.write_all(words[shown])?;
                writeln!(err)?;
                if shown == from {
                    break;
                }
                shown = held[&shown];
            }
            // Only one of the same pairs goes, the last one.
            if let Some(last) = graph[from].next.iter().rposition(|&to| to == at) {
                graph[from].next.remove(last);
            }
            if let Some(one) = holders[at].iter().position(|&place| place == places[from]) {
                holders[at].swap_remove(one);
            }
            graph[at].incoming -= 1;
            if graph[at].incoming == 0 {
                ready.push_back(at);
            }
        }
    });
    diag.finish(result, failed.into())
}
use std::{
    collections::{HashMap, VecDeque},
    ffi::OsStr,
    io::{Read, Write},
};
#[derive(Default)]
struct Node {
    incoming: usize,
    next: Vec<usize>,
    done: bool,
}
