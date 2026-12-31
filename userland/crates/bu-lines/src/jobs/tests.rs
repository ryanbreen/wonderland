//! Messages in pieces, damaged ones, the bounds of what is kept, and what programs do to the
//! text.
use super::{
    channel::{Channel, Mode, State, Which},
    run::words_of,
};
use crate::{Editor, Options};
use std::{fs::File, time::Instant};

/// A channel from which something can still come, though this never does.
fn open(state: &mut State, mode: Mode) {
    let nothing = File::open("/dev/null").expect("the empty device");
    state.connect(Which::Out, Some(nothing.into()), None);
    state.part(Which::Out).mode = mode;
}
/// All messages of some data that comes in pieces of so many bytes, and what is left of it.
fn messages(mode: Mode, data: &[u8], size: impl Fn(usize) -> usize) -> (Vec<String>, usize) {
    let channel = Channel::new(1);
    let mut state = channel.state.borrow_mut();
    open(&mut state, mode);
    let part = state.part(Which::Out);
    let (mut all, mut rest) = (Vec::new(), data);
    while !rest.is_empty() {
        let (piece, more) = rest.split_at(size(rest.len()).clamp(1, rest.len()));
        rest = more;
        part.take(piece);
        // Each turn takes something away, or it is the last one.
        for turn in 0.. {
            assert!(turn <= data.len(), "{data:?} does not end");
            all.push(match mode.has_values() {
                false => match part.message() {
                    Some(message) => String::from_utf8_lossy(&message).into_owned(),
                    None => break,
                },
                true => match part.value() {
                    Ok(Some(value)) => format!("{value:?}"),
                    Ok(None) if part.values.is_empty() => break,
                    Ok(None) => continue,
                    Err(error) => {
                        crate::texts::what_about();
                        error.into()
                    }
                },
            });
        }
    }
    (all, part.all().len())
}

const LINES: &[u8] = b"one\ntwo\r\n\n three\nfour";
const VALUES: &[u8] = b"[1,\"a]\\\"b\"] {\"a\":[{}]}\n17 \"x\"\r\n[2, null]\n[";
const SCRIPT: &[u8] = b"[1,,'a]'] {a:[{}],}\n'x'";
const PACKETS: &[u8] =
    b"Content-Length: 11\r\n\r\n{\"id\":[1]} content-length: 2\r\nContent-Type: x\r\n\r\n{}Con";

#[test]
fn pieces_make_the_same_messages() {
    let count = |mode, data| {
        let whole = messages(mode, data, |rest| rest);
        for size in 1..data.len() {
            assert_eq!(messages(mode, data, |_| size), whole, "{mode:?} in {size}");
        }
        (whole.0.len(), whole.1)
    };
    assert_eq!(count(Mode::Lines, LINES), (4, 4));
    assert_eq!(count(Mode::Json, VALUES), (5, 1));
    assert_eq!(count(Mode::Js, SCRIPT), (3, 0));
    assert_eq!(count(Mode::Lsp, PACKETS), (2, 3));
}

#[test]
fn damaged_messages_come_to_an_end() {
    let mut seed = 5u64;
    let mut below = |end: usize| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) as usize % end
    };
    for _ in 0..4000 {
        let (mode, data) = [
            (Mode::Lines, LINES),
            (Mode::Json, VALUES),
            (Mode::Js, SCRIPT),
            (Mode::Lsp, PACKETS),
        ][below(4)];
        let mut data = data.to_vec();
        for _ in 0..1 + below(4) {
            let at = below(data.len());
            match below(3) {
                0 => data[at] = b"\0\n\"'[]{}\\:,9\xff"[below(13)],
                1 => drop(data.remove(at)),
                _ => data.insert(at, b"\0\n\"'[]{}\\:,9\xff"[below(13)]),
            }
        }
        let size = 1 + below(9);
        messages(mode, &data, |_| size);
    }
}

#[test]
fn a_long_message_in_small_pieces_is_looked_at_once() {
    let long = [b"[\"".to_vec(), vec![b'a'; 4 << 20], b"\"]\n".to_vec()].concat();
    let start = Instant::now();
    for mode in [Mode::Json, Mode::Lines] {
        assert_eq!(messages(mode, &long, |_| 100).0.len(), 1);
    }
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}

#[test]
fn commands_have_their_words() {
    let words = |text: &str| -> Vec<String> {
        let words = words_of(text.as_bytes());
        words
            .iter()
            .map(|word| String::from_utf8_lossy(word).into_owned())
            .collect()
    };
    assert_eq!(
        words("  a  b\\ c \"d e\"f \"\" 'g h'"),
        ["a", "b c", "d ef", "", "'g", "h'"]
    );
    assert_eq!(words(" "), [""; 0]);
    assert_eq!(words("a \"b c"), ["a", "b c"]);
}

fn editor() -> Editor {
    let mut e = Editor::new(Options {
        ex: true,
        ..Default::default()
    });
    e.load(b"doc", b"text\n", Default::default());
    e
}
/// Run some commands, each of which has to do.
fn run(e: &mut Editor, lines: &[&str]) {
    for line in lines {
        let ran = e.command(line.as_bytes(), &mut std::io::empty(), &mut Vec::new());
        assert!(ran.is_ok(), "{line}: {ran:?}");
    }
}

#[test]
fn a_program_that_never_ends_leaves_time_for_others() {
    let mut e = editor();
    run(
        &mut e,
        &[
            "let g:n = 0",
            "let g:j = job_start(['yes'], {'out_cb': {-> execute('let g:n += 1')}})",
        ],
    );
    let start = Instant::now();
    while start.elapsed().as_millis() < 1500 {
        let turn = Instant::now();
        e.run_jobs(&mut Vec::new());
        assert!(turn.elapsed().as_secs() < 5);
    }
    run(
        &mut e,
        &[
            "if g:n < 1 | throw 'none' | endif",
            "call job_stop(g:j, 'kill')",
        ],
    );
    e.end_jobs();
}

/// Let programs go on until all is over.
fn wait(e: &mut Editor) {
    let start = Instant::now();
    while e.has_jobs() && start.elapsed().as_secs() < 60 {
        e.wait_for_jobs(super::SELDOM, None);
        e.run_jobs(&mut Vec::new());
    }
    assert!(!e.has_jobs());
}

#[test]
fn no_line_of_much_output_is_lost() {
    let mut e = editor();
    run(&mut e, &["let g:j = job_start(['seq', '50000'], {'out_io': 'buffer', 'out_name': 'o', 'out_msg': 0})"]);
    wait(&mut e);
    run(&mut e, &["if getbufline('o', 1, '$') != map(range(1, 50000), 'string(v:val)') | throw 'lost' | endif"]);
}

#[test]
fn what_a_function_takes_away_is_gone_for_the_others() {
    let mut e = editor();
    run(
        &mut e,
        &[
            "let g:Gone = {-> execute(['bwipe! three', 'call ch_close(g:j)', 'unlet g:j'])}",
            "let g:j = job_start(['cat'], {'out_io': 'buffer', 'out_name': 'three', 'callback': g:Gone, 'exit_cb': {-> execute('let g:end = 1')}})",
            "call ch_sendraw(g:j, \"one\\ntwo\\nthree\\n\")",
        ],
    );
    wait(&mut e);
    run(
        &mut e,
        &["if exists('g:j') || bufexists('three') | throw 'there' | endif"],
    );
}
