//! Messages in pieces, damaged ones, the bounds of what is kept, and what programs do to the
//! text.
use super::{
    channel::{Channel, Mode, State, Which},
    run::words_of,
};
use crate::{tests::with_file, Editor, Options};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::unix::net::UnixListener,
    path::Path,
    time::{Duration, Instant},
};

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
                    Ok(Some((value, _))) => format!("{value:?}"),
                    Ok(None) => break,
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
/// The same with a folder for @.
fn run_in(e: &mut Editor, dir: &Path, lines: &[&str]) {
    let dir = dir.display().to_string();
    let lines: Vec<_> = lines.iter().map(|line| line.replace('@', &dir)).collect();
    run(e, &lines.iter().map(|line| &line[..]).collect::<Vec<_>>());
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

#[test]
fn a_program_that_says_nothing_here_gets_all_of_its_input() {
    with_file("fed", b"", |e, dir| {
        // Nobody holds on to the second one. The last one takes what comes later.
        run_in(
            e,
            dir,
            &[
                "let g:said = []",
                "call setline(1, map(range(30000), 'v:val . repeat(\"x\", 20)'))",
                "let g:how = {'in_io': 'buffer', 'in_buf': bufnr('%'), 'out_io': 'file', 'out_name': '@/x', 'err_io': 'null'}",
                "let g:j = job_start(['sh', '-c', 'sleep 0.1; cat'], extend({'close_cb': {-> add(g:said, len(readfile('@/x')))}}, g:how))",
                "call job_start(['sh', '-c', 'sleep 0.1; cat'], extend({'out_name': '@/y'}, g:how, 'keep'))",
                "let g:k = job_start(['cat'], {'out_io': 'file', 'out_name': '@/z', 'err_io': 'null'})",
            ],
        );
        for line in ["one\\n", "two\\n"] {
            e.run_jobs(&mut Vec::new());
            run(e, &[&format!("call ch_sendraw(g:k, \"{line}\")")]);
        }
        run(e, &["call ch_close_in(g:k)"]);
        wait(e);
        run_in(
            e,
            dir,
            &[
                "if g:said != [30000] || len(readfile('@/y')) != 30000 | throw string(g:said) | endif",
                "if readfile('@/z') != ['one', 'two'] | throw 'z' | endif",
            ],
        );
    });
}

#[test]
fn a_terminal_takes_the_place_of_the_pipes_alone() {
    with_file("pty", b"pear\nfig\n", |e, dir| {
        // Measured.
        run_in(
            e,
            dir,
            &[
                "let g:how = {'pty': 1, 'in_io': 'buffer', 'in_buf': bufnr('%'), 'out_io': 'file', 'out_name': '@/x', 'err_io': 'null'}",
                "let g:ask = 'for i in 0 1 2; do test -t $i && echo yes || echo no; done; '",
                "let g:j = job_start(['sh', '-c', g:ask . 'cat'], g:how)",
                "let g:said = []",
                "let g:k = job_start(['sh', '-c', g:ask], {'pty': 1, 'out_cb': {c, line -> add(g:said, line)}})",
            ],
        );
        wait(e);
        run_in(
            e,
            dir,
            &[
                "if readfile('@/x') != ['no', 'no', 'no', 'pear', 'fig'] | throw string(readfile('@/x')) | endif",
                "if g:said != ['yes', 'yes', 'no'] | throw string(g:said) | endif",
            ],
        );
    });
}

/// Something that listens in a folder, says some data to whoever comes, and then what comes back
/// until so many bytes are there.
fn peer(dir: &Path, says: &'static [u8], takes: usize) -> std::thread::JoinHandle<Vec<u8>> {
    let listener = UnixListener::bind(dir.join("s")).unwrap();
    std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        let mut data = vec![0; takes];
        socket.write_all(says).unwrap();
        let mut count = 0;
        while count < takes {
            match socket.read(&mut data[count..]) {
                Ok(0) | Err(_) => break,
                Ok(more) => count += more,
            }
        }
        data.truncate(count);
        data
    })
}

#[test]
fn what_a_server_asks_for_is_no_answer() {
    with_file("asks", b"", |e, dir| {
        const SAYS: &[u8] = b"Content-Length: 26\r\n\r\n{\"id\":1,\"method\":\"theirs\"}Content-Length: 22\r\n\r\n{\"id\":1,\"result\":\"it\"}";
        let server = peer(dir, SAYS, 1);
        run(
            e,
            &[
                "let g:said = []",
                &format!("let g:c = ch_open('unix:{}/s', {{'mode': 'lsp', 'callback': {{c, m -> add(g:said, m.method)}}}})", dir.display()),
                "let g:a = ch_evalexpr(g:c, {'method': 'ours'})",
            ],
        );
        e.run_jobs(&mut Vec::new());
        run(
            e,
            &[
                "if get(g:a, 'result') != 'it' || g:said != ['theirs'] | throw string([g:a, g:said]) | endif",
            ],
        );
        server.join().unwrap();
    });
}

#[test]
fn another_machine_commands_nothing() {
    for afar in [false, true] {
        with_file("afar", b"", |e, dir| {
            let says = b"[\"ex\",\"let g:x = 1\"]\n[\"expr\",\"1+1\",-1]\n[0,\"text\"]\n";
            let answer: &[u8] = if afar {
                b"[-1,\"ERROR\"]\n"
            } else {
                b"[-1,2]\n"
            };
            let server = peer(dir, says, answer.len());
            run(
                e,
                &[
                    "let [g:x, g:said] = [0, []]",
                    &format!("let g:c = ch_open('unix:{}/s', {{'callback': {{c, m -> add(g:said, m)}}}})", dir.display()),
                ],
            );
            let state = &e.jobs.channels.last().unwrap().state;
            assert!(!std::mem::replace(&mut state.borrow_mut().afar, afar));
            let mut said = Vec::new();
            for _ in 0..50 {
                e.wait_for_jobs(super::LOOK, None);
                e.run_jobs(&mut said);
            }
            assert_eq!(server.join().unwrap(), answer);
            let said = String::from_utf8(said).unwrap();
            assert_eq!(said.contains("refused: ex"), afar, "{said}");
            // What is no command goes on.
            let is = format!(
                "if [g:x, g:said] != [{}, ['text']] | throw string(g:said) | endif",
                usize::from(!afar)
            );
            run(e, &[&is]);
        });
    }
}

#[test]
fn what_waits_for_someone_has_a_bound() {
    let channel = Channel::new(1);
    let mut state = channel.state.borrow_mut();
    open(&mut state, Mode::Json);
    let part = state.part(Which::Out);
    let few = b"[0,1]\n".repeat(100_000);
    part.take(&few);
    assert!(part.next_kept(|_| false).is_ok_and(|found| found.is_none()));
    assert!(!part.has_room());
    // One that is taken makes room for one.
    assert!(part.kept(|_| true).is_some() && part.has_room());
    part.drop_all();
    assert!(part.has_room() && !part.has_more());
    let long = [b"[0,\"", &vec![b'a'; 9 << 20][..], b"\"]\n"].concat();
    for _ in 0..8 {
        part.take(&long);
        assert!(part.next_kept(|_| false).is_ok_and(|found| found.is_none()));
    }
    assert!(!part.has_room());
}
