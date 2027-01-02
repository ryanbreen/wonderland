//! A client only draws what changed. Whatever a program writes and a user does, its terminal has to look as it does after all is
//! drawn anew. The tests of tmux and of screen have this in common.
use bu_mux::{
    cell::{Glyph, Look, BLINK, BOLD, DIM, ITALICS},
    history,
};
use bu_sys::terminal::{Winsize, O_NOCTTY};
use libvt::TermEmu;
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::{
        fd::AsFd,
        unix::fs::{OpenOptionsExt, PermissionsExt},
    },
    path::Path,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// Numbers that are the same for the same seed.
pub struct Random(pub u64);

impl Random {
    pub fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % limit
    }
    pub fn of<'a, T: ?Sized>(&mut self, all: &[&'a T]) -> &'a T {
        all[self.below(all.len())]
    }
}

pub struct Program {
    pub command: fn(&Path, &[&str]) -> Command,
    pub start: &'static [&'static str],
    /// A question that changes nothing. By its answer the server has done what came before it, however busy the machine is.
    pub asks: &'static [&'static str],
    /// What draws everything anew.
    pub redraw: &'static [&'static str],
    /// What a user can do. Each has the keys that end it, if it does not end by itself.
    pub does: &'static [(&'static [&'static str], &'static [u8])],
    pub end: &'static [&'static str],
}

/// The program of each window: it leaves its terminal to the test, and tells its name.
pub const HOLD: &str = "stty raw -echo; tty >> ttys; exec sleep 1000";

/// Something that a program could write.
fn piece(random: &mut Random) -> String {
    let count = |random: &mut Random, limit| random.below(limit) + 1;
    match random.below(100) {
        0..30 => (0..count(random, 30))
            .map(|_| random.of(&["a", "b", "x", "y", " ", "0", "7", "#"]))
            .collect(),
        30..38 => "\r\n".repeat(count(random, 6)),
        38..52 => format!("\x1b[{};{}H", count(random, 24), count(random, 80)),
        52..64 => format!(
            "\x1b[{}m",
            random.of(&[
                "0",
                "1",
                "31",
                "44",
                "7",
                "4",
                "38;5;200",
                "48;2;1;2;3",
                "4:3",
                "9",
                "2",
                "97",
                "41"
            ])
        ),
        64..69 => random
            .of(&["語", "漢字", "é", "e\u{301}", "😀", "─│┌"])
            .to_owned(),
        69..73 => {
            let top = count(random, 10);
            format!("\x1b[{top};{}r", top + count(random, 10))
        }
        73..77 => "\x1b[r".to_owned(),
        77..83 => format!(
            "\x1b[{}{}",
            count(random, 5),
            random.of(&["L", "M", "P", "X", "@", "S", "T"])
        ),
        83..89 => random
            .of(&["\x1b[K", "\x1b[1K", "\x1b[J", "\x1b[1J", "\x1b[2J"])
            .to_owned(),
        89..91 => random.of(&["\x1b[?5h", "\x1b[?5l"]).to_owned(),
        91..93 => random.of(&["\x1b[?25l", "\x1b[?25h"]).to_owned(),
        93..97 => random.of(&["\x1b[?1049h", "\x1b[?1049l"]).to_owned(),
        // They go again soon, because no row is drawn alone while a program has colors of its own.
        97..99 => random
            .of(&[
                "\x1b]4;1;#123456\x07",
                "\x1b]11;#102030\x07",
                "\x1b]104\x07\x1b]111\x07",
                "\x1b]104\x07\x1b]111\x07",
                "\x1b]104\x07\x1b]111\x07",
            ])
            .to_owned(),
        _ => "\x1bM".repeat(count(random, 4)),
    }
}

/// The terminal of the client, which also answers it.
struct Seen {
    vt: TermEmu,
    last: Instant,
}

type Picture = (Vec<Vec<Glyph>>, Option<(usize, usize)>, bool);

fn picture(seen: &Mutex<Seen>) -> Picture {
    let vt = &seen.lock().unwrap().vt;
    // The color of the text of an empty place cannot be seen, nor whether that is bold, unless it has a line or is reversed.
    let seen = |glyph: Glyph| {
        if glyph.ch == ' ' && glyph.look.attrs & !(BOLD | DIM | ITALICS | BLINK) == 0 {
            Glyph::space(Look {
                bg: glyph.look.bg,
                ..Look::default()
            })
        } else {
            glyph
        }
    };
    let rows = (0..vt.size().1)
        .map(|y| {
            history::glyphs(vt, vt.row(y))
                .into_iter()
                .map(seen)
                .collect()
        })
        .collect();
    (
        rows,
        vt.cursor_visible().then(|| vt.cursor()),
        vt.reversed(),
    )
}

fn text(row: &[Glyph]) -> String {
    row.iter()
        .filter(|glyph| glyph.width != 0)
        .map(|glyph| glyph.ch)
        .collect()
}

/// Wait until nothing more comes for some time.
fn rest(seen: &Mutex<Seen>, time: u64) {
    loop {
        let quiet = seen.lock().unwrap().last.elapsed();
        match Duration::from_millis(time).checked_sub(quiet) {
            Some(more) if !more.is_zero() => std::thread::sleep(more),
            _ => return,
        }
    }
}

fn spawn(program: &Program, folder: &Path, words: &[&str]) -> Child {
    (program.command)(folder, words)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

fn run(program: &Program, folder: &Path, words: &[&str]) {
    let _ = spawn(program, folder, words).wait();
}

/// Do so many random things, and look after each.
pub fn play(program: &Program, seed: u64, steps: usize) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
        % 1_000_000_000;
    let folder = std::env::temp_dir().join(format!("d-{seed}-{}-{now}", std::process::id()));
    fs::create_dir(&folder).unwrap();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
    let (master, slave) = bu_sys::process::terminal_pair().unwrap();
    let (mut master, slave) = (File::from(master), File::from(slave));
    let mut size = (80, 24);
    let set_size = |master: &File, (w, h): (usize, usize)| {
        bu_sys::terminal::set_window_size(
            master.as_fd(),
            &Winsize {
                ws_row: h as u16,
                ws_col: w as u16,
                ws_xpixel: 0,
                ws_ypixel: 0,
            },
        )
        .unwrap()
    };
    set_size(&master, size);
    let seen = Arc::new(Mutex::new(Seen {
        vt: TermEmu::new_pane(size.0, size.1),
        last: Instant::now(),
    }));
    let (mut from, own) = (master.try_clone().unwrap(), seen.clone());
    std::thread::spawn(move || {
        let mut buffer = [0; 65536];
        while let Ok(count @ 1..) = from.read(&mut buffer) {
            let mut own = own.lock().unwrap();
            own.vt.feed(&buffer[..count]);
            own.last = Instant::now();
            let replies: Vec<u8> = own.vt.replies.drain(..).collect();
            let _ = from.write_all(&replies);
        }
    });
    let mut child = (program.command)(&folder, program.start);
    child
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave.try_clone().unwrap());
    bu_sys::launch::new_session(&mut child, true);
    let mut child = child.spawn().unwrap();
    let ttys = || {
        fs::read_to_string(folder.join("ttys"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let start = Instant::now();
    while ttys().is_empty() {
        assert!(start.elapsed() < Duration::from_secs(20), "no window came");
        std::thread::sleep(Duration::from_millis(10));
    }
    rest(&seen, 200);
    let mut random = Random(seed);
    let mut open: &[u8] = b"";
    let (mut told, mut waiting) = (Vec::new(), Vec::new());
    for step in 0..steps {
        match random.below(12) {
            0 if open.is_empty() => {
                size = (40 + random.below(60), 12 + random.below(20));
                told.push(format!("size {size:?}"));
                seen.lock().unwrap().vt.resize(size.0, size.1);
                set_size(&master, size);
                rest(&seen, 100);
            }
            1 | 2 if open.is_empty() => {
                let (words, end) = program.does[random.below(program.does.len())];
                told.push(format!("{words:?}"));
                // What a key ends can take as long as that.
                if end.is_empty() {
                    run(program, &folder, words);
                } else {
                    let (before, start) = (picture(&seen), Instant::now());
                    waiting.push(spawn(program, &folder, words));
                    while start.elapsed() < Duration::from_secs(2) && picture(&seen) == before {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                }
                open = end;
                rest(&seen, 60);
            }
            1..4 if !open.is_empty() => {
                told.push(format!("{:?}", String::from_utf8_lossy(open)));
                master.write_all(std::mem::take(&mut open)).unwrap();
                rest(&seen, 60);
            }
            _ => {}
        }
        // Four letters that nothing else has.
        let mark: String = format!("{step:04}")
            .bytes()
            .map(|digit| char::from(digit - b'0' + b'C'))
            .collect();
        let ttys = ttys();
        let place = random.below(ttys.len());
        let mut out: String = (0..1 + random.below(10))
            .map(|_| piece(&mut random))
            .collect();
        told.push(format!("to {place}: {out:?}"));
        out += &format!("\x1b7\x1b[0m\x1b[1;1H{mark}\x1b8");
        // A window can have ended by now.
        if let Ok(mut tty) = File::options()
            .write(true)
            .custom_flags(O_NOCTTY)
            .open(&ttys[place])
        {
            let _ = tty.write_all(out.as_bytes());
        }
        // Something can lie over it, or it is in a window that nobody sees.
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(400)
            && !picture(&seen).0.iter().any(|row| text(row).contains(&mark))
        {
            std::thread::sleep(Duration::from_millis(2));
        }
        run(program, &folder, program.asks);
        rest(&seen, 40);
        let before = picture(&seen);
        run(program, &folder, program.redraw);
        rest(&seen, 40);
        // On a busy machine half of it can be there, and then nothing for that time. A wrong picture stays wrong.
        let (mut after, start) = (picture(&seen), Instant::now());
        while before != after && start.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(10));
            after = picture(&seen);
        }
        if before != after {
            for (y, (one, other)) in before.0.iter().zip(&after.0).enumerate() {
                if let Some(x) = (0..one.len()).find(|&x| one[x] != other[x]) {
                    eprintln!(
                        "row {y}, column {x}: {:?}\n instead of {:?}\n {:?}\n {:?}",
                        one[x],
                        other[x],
                        text(one),
                        text(other)
                    );
                }
            }
            eprintln!(
                "cursor {:?} {}, instead of {:?} {}",
                before.1, before.2, after.1, after.2
            );
            run(program, &folder, program.end);
            panic!("seed {seed}, step {step}: another picture than when all is drawn anew, after {:#?}", &told[told.len().saturating_sub(6)..]);
        }
    }
    run(program, &folder, program.end);
    for mut child in waiting {
        let _ = child.wait();
    }
    let _ = child.wait();
    let _ = fs::remove_dir_all(&folder);
}
