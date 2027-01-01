//! Where a menu lies, which row of it is picked, and what goes on while it is shown.
use super::{
    odd_tests::{holds, with_file},
    Visual,
};
use bu_lines::{Answer, Asks, Opener, Press};
use bu_screen::Key;
use std::{cell::RefCell, collections::VecDeque, rc::Rc, time::Duration};

const MENU: &str = "set mouse=a mousemodel=popup_setpos\n\
    let g:log = []\n\
    nnoremenu 1.10 PopUp.One :call add(g:log, 'one')<CR>\n\
    nnoremenu 1.20 PopUp.Two :call add(g:log, 'two')<CR>\n\
    nnoremenu 1.30 PopUp.Three :call add(g:log, 'three')<CR>\n";

/// Somebody who does one thing after the other with the menus, and then goes away.
struct Hand(RefCell<VecDeque<Press>>);

impl Hand {
    fn with(presses: impl IntoIterator<Item = Press>) -> Option<Rc<dyn Asks>> {
        Some(Rc::new(Self(RefCell::new(presses.into_iter().collect()))))
    }
}
impl Asks for Hand {
    fn ask(&self, _: &[u8], _: &Opener) -> Answer {
        Answer::Edit
    }
    fn choose(&self, _: &[u8], _: &str, _: &[u8]) -> Option<u8> {
        None
    }
    fn agree(&self, _: &[u8], _: &str) -> (bool, String) {
        (false, String::new())
    }
    fn warn(&self, _: &[u8], _: &str, _: &[u8]) -> (Option<u8>, bool) {
        (None, false)
    }
    fn press(&self, _: Option<Duration>) -> Press {
        self.0.borrow_mut().pop_front().unwrap_or(Press::Gone)
    }
}

fn key(byte: u8) -> Press {
    Press::Key(vec![byte])
}
/// What the terminal says of the mouse, at a row and a column from 1.
fn report(button: u8, (row, col): (usize, usize), last: char) -> Vec<u8> {
    format!("\x1b[<{button};{col};{row}{last}").into_bytes()
}
fn mouse(vi: &mut Visual, button: u8, at: (usize, usize), last: char) {
    let key = vi.mouse_key(&report(button, at, last)).unwrap();
    vi.key(key, &mut Vec::new());
}
fn with_menu(name: &str, test: impl FnOnce(&mut Visual, &dyn Fn(&mut Visual, &str))) {
    with_file(name, b"one\ntwo\nthree\nfour\nfive\nsix\n", |vi, dir| {
        holds(vi, dir, MENU);
        test(vi, &|vi, lines| holds(vi, dir, lines));
    });
}

#[test]
fn a_menu_lies_in_the_rows_that_are_drawn() {
    const SIZES: [(usize, usize); 7] =
        [(24, 80), (1, 1), (1, 80), (2, 9), (3, 2), (24, 3), (5, 30)];
    with_menu("menu-place", |vi, run| {
        for command in ["set cmdheight=1", "set cmdheight=2", "set cmdheight=9"] {
            run(vi, &format!("{command}\n"));
            for first in SIZES {
                for then in SIZES {
                    for at in [(1, 1), (4, 2), (23, 80), (24, 1), (24, 80), (99, 999)] {
                        vi.frame(first.0, first.1);
                        mouse(vi, 2, at, 'M');
                        assert!(vi.editor.pulled.is_some());
                        for (rows, cols) in [first, then, first] {
                            vi.frame(rows, cols);
                            let area = vi.editor.pulled.as_ref().unwrap().area;
                            let end = (area.top + area.height, area.left + area.width);
                            assert!(
                                end.0 <= rows && end.1 <= cols,
                                "{at:?} {rows} {cols} {area:?}"
                            );
                        }
                        vi.key(Key::Down, &mut Vec::new());
                        vi.key(Key::Escape, &mut Vec::new());
                        vi.frame(first.0, first.1);
                        assert!(vi.editor.pulled.is_none());
                    }
                }
            }
        }
        run(vi, "call Is(g:log, [])\n");
    });
}

#[test]
fn a_button_that_goes_up_where_it_went_down_picks_nothing() {
    with_menu("menu-release", |vi, run| {
        // Here the menu has room only over the pointer.
        vi.frame(4, 80);
        for at in [(1, 1), (2, 2), (3, 3), (4, 4)] {
            mouse(vi, 2, at, 'M');
            vi.frame(4, 80);
            mouse(vi, 2, at, 'm');
            assert!(vi.editor.pulled.is_some());
            run(vi, "call Is(g:log, [])\n");
            vi.key(Key::Escape, &mut Vec::new());
        }
        // With a pointer that moved it does.
        mouse(vi, 2, (1, 2), 'M');
        vi.frame(4, 80);
        let top = vi.editor.pulled.as_ref().unwrap().area.top;
        mouse(vi, 34, (top + 2, 3), 'M');
        mouse(vi, 2, (top + 2, 3), 'm');
        assert!(vi.editor.pulled.is_none());
        run(vi, "call Is(g:log, ['two'])\n");
    });
}

#[test]
fn another_menu_has_no_row_that_is_picked() {
    with_menu("menu-anew", |vi, run| {
        vi.frame(24, 80);
        mouse(vi, 2, (1, 1), 'M');
        vi.frame(24, 80);
        vi.key(Key::Down, &mut Vec::new());
        vi.key(Key::Down, &mut Vec::new());
        assert_eq!(vi.editor.pulled.as_ref().unwrap().picked, Some(1));
        run(vi, "aunmenu PopUp.Two\naunmenu PopUp.Three\n");
        mouse(vi, 2, (5, 60), 'M');
        assert_eq!(vi.editor.pulled.as_ref().unwrap().picked, None);
        vi.frame(24, 80);
        vi.key(Key::Enter, &mut Vec::new());
        assert!(vi.editor.pulled.is_none());
        run(vi, "call Is(g:log, [])\n");
    });
}

#[test]
fn functions_run_to_their_end_while_a_menu_is_open() {
    with_menu("menu-functions", |vi, run| {
        run(
            vi,
            "function! Both(what)\n\
            call add(g:log, a:what)\n\
            call add(g:log, a:what . ' again')\n\
            return 'x'\n\
            endfunction\n",
        );
        vi.frame(24, 80);
        mouse(vi, 2, (1, 1), 'M');
        vi.frame(24, 80);
        run(
            vi,
            "call timer_start(0, {-> Both('timer')})\n\
            autocmd User Mine call Both('event')\n\
            doautocmd User Mine\n\
            call Is(g:log, ['event', 'event again'])\n\
            let g:log = []\n",
        );
        vi.pass_time(&mut Vec::new());
        assert!(vi.editor.pulled.is_some());
        run(
            vi,
            "call Is(g:log, ['timer', 'timer again'])\n\
            set laststatus=2 statusline=%{Both('line')}\n\
            let g:log = []\n",
        );
        vi.frame(24, 80);
        run(vi, "call Is(g:log[:1], ['line', 'line again'])\n");
        vi.key(Key::Escape, &mut Vec::new());
    });
}

#[test]
fn a_function_goes_on_when_its_menu_has_ended() {
    let picks: [(Vec<Press>, &str); 8] = [
        (vec![key(b'j'), key(13)], "['before', 'one', 'after']"),
        (
            vec![key(b'j'), Press::Nothing, key(b'j'), key(13)],
            "['before', 'two', 'after']",
        ),
        (vec![key(b'j'), key(27)], "['before', 'after']"),
        (vec![key(13)], "['before', 'after']"),
        (
            vec![
                key(b'j'),
                Press::Screen(1, 2),
                key(b'j'),
                Press::Screen(9, 30),
                key(13),
            ],
            "['before', 'two', 'after']",
        ),
        // The menu of the first row, where the cursor is, starts in the one below.
        (
            vec![Press::Mouse(report(0, (3, 2), 'M'))],
            "['before', 'two', 'after']",
        ),
        (
            vec![Press::Mouse(report(0, (20, 70), 'M'))],
            "['before', 'after']",
        ),
        // Nobody is there any more.
        (Vec::new(), "['before', 'after']"),
    ];
    with_menu("menu-waits", |vi, run| {
        run(
            vi,
            "function! Ask()\n\
            call add(g:log, 'before')\n\
            popup PopUp\n\
            call add(g:log, 'after')\n\
            endfunction\n",
        );
        for (presses, log) in picks {
            vi.frame(24, 80);
            vi.editor.asker = Hand::with(presses);
            run(vi, "let g:log = []\ncall Ask()\n");
            assert!(vi.editor.pulled.is_none());
            run(vi, &format!("call Is(g:log, {log})\n"));
        }
    });
}
