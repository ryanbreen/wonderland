//! No program can end the server with what it writes: whatever that is, and however small its pane gets, there is a frame.
mod wild;

use bu_mux::{
    cell::Look,
    history::{self, History},
    terminal::{self, Piece, Screen, Terminal},
};
use libvt::TermEmu;
use std::{panic::AssertUnwindSafe, time::Instant};
use wild::{wild, Random};

/// A pane as a frame has it.
fn frame(vt: &TermEmu, cell: (usize, usize)) -> Screen {
    let (w, h) = vt.size();
    let mut screen = Screen::new(w, h);
    for y in 0..h { screen.put(0, y, w, &history::glyphs(vt, vt.row(y))); }
    let points: usize = vt.strips().iter().map(|strip| strip.w * cell.0 * cell.1).sum();
    if points > libvt::POINTS { return screen; }
    for strip in vt.strips() {
        let number = 1 << 31 | strip.number << 10 | strip.piece as u32;
        assert!(strip.piece < strip.picture.cells.1 && strip.x + strip.w <= w);
        screen.fill(strip.x, strip.y, strip.w, 1, cell_of(number));
        screen.pictures.insert(number, Piece { picture: strip.picture.clone(), row: strip.piece, cell });
    }
    screen
}

fn cell_of(number: u32) -> bu_mux::cell::Glyph { bu_mux::cell::Glyph::space(Look { link: number, ..Look::default() }) }

fn play(seed: u64, own: bool) {
    let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let mut terminal = Terminal::default();
    (terminal.has, terminal.colors, terminal.utf8) = (u32::MAX, 1 << 24, true);
    let mut vt = if own { TermEmu::new_screen_pane(80, 24) } else { TermEmu::new_pane(80, 24) };
    let mut history = History { limit: random.below(3) * 300, is_exact: own, ..History::default() };
    let (mut shown, mut cell) = (None, (16, 32));
    let mut told: Vec<String> = Vec::new();
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        for _ in 0..200 {
            let what = random.below(24);
            match what {
                0 | 1 => {
                    let side = |random: &mut Random, usual: usize| match random.below(3) { 0 => 1, 1 => 1 + random.below(4), _ => 1 + random.below(usual) };
                    let (w, h) = (side(&mut random, 150), side(&mut random, 60));
                    told.push(format!("size {w} {h}"));
                    if own || random.below(4) == 0 { history::resize_from_bottom(&mut vt, &mut history, w, h); } else { history::resize(&mut vt, &mut history, w, h); }
                }
                2 => {
                    cell = (1 + random.below(40), 1 + random.below(60));
                    vt.set_cell_size(cell);
                }
                3 => history::drop_below(&mut vt, &mut history),
                4 => vt.forget_links(),
                5 => history.set_limit(random.below(400)),
                _ => {
                    let bytes = wild(&mut random);
                    told.push(format!("{:?}", String::from_utf8_lossy(&bytes[..bytes.len().min(300)])));
                    vt.feed(&bytes);
                }
            }
            vt.notices();
            vt.replies.clear();
            if random.below(3) > 0 { history.drain(&mut vt); }
            for line in history.lines.iter().rev().take(3) { line.glyphs(); }
            if random.below(3) > 0 {
                vt.forget_pictures();
                let now = frame(&vt, if random.below(3) == 0 { (7, 15) } else { cell });
                terminal::update(&terminal, shown.as_mut(), &now, None);
                shown = Some(now);
            }
        }
    }));
    if result.is_err() { panic!("seed {seed}: {:#?}", &told[told.len().saturating_sub(4)..]); }
}

#[test]
fn whatever_a_program_writes_there_is_a_frame() {
    let start = Instant::now();
    let threads = (0..4).map(|thread| {
        std::thread::spawn(move || {
            let mut count = 0;
            for seed in (wild::seed()..).step_by(4) {
                play(seed + thread, thread == 3);
                count += 1;
                if start.elapsed() > wild::time() { break; }
            }
            count
        })
    });
    let threads: Vec<_> = threads.collect();
    let count: usize = threads.into_iter().map(|thread| thread.join().unwrap()).sum();
    println!("{count} panes");
}
