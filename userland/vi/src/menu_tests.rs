//! Where a menu lies, which row of it is picked, and what goes on while it is shown.
use super::{
    odd_tests::{holds, with_file},
    tests::press,
    Visual,
};
use bu_screen::Key;

const MENU: &str = "set mouse=a mousemodel=popup_setpos\n\
    let g:log = []\n\
    nnoremenu 1.10 PopUp.One :call add(g:log, 'one')<CR>\n\
    nnoremenu 1.20 PopUp.Two :call add(g:log, 'two')<CR>\n\
    nnoremenu 1.30 PopUp.Three :call add(g:log, 'three')<CR>\n";

/// A function that shows a menu, and what it says of an error.
const ASK: &str = "function! Ask()\n\
    call add(g:log, 'before')\n\
    try\n\
    popup PopUp\n\
    catch\n\
    call add(g:log, matchstr(v:exception, 'E\\d\\+'))\n\
    endtry\n\
    call add(g:log, 'after')\n\
    return ''\n\
    endfunction\n";

/// Type keys as the screen does, where the menu of a function opens before the next one.
fn types(vi: &mut Visual, keys: &[u8]) {
    for key in keys {
        vi.show_next_menu();
        press(vi, &[*key]);
    }
    vi.show_next_menu();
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
fn a_function_ends_before_its_menu_opens() {
    let picks: [(&[u8], &str); 5] = [
        (b"j\r", "['before', 'after', 'one']"),
        (b"jj\r", "['before', 'after', 'two']"),
        (b"j\x1b", "['before', 'after']"),
        (b"\r", "['before', 'after']"),
        (b"j\x03", "['before', 'after']"),
    ];
    with_menu("menu-asked", |vi, run| {
        run(vi, ASK);
        for (keys, log) in picks {
            run(vi, "let g:log = []\n");
            types(vi, b":call Ask()\r");
            assert!(vi.editor.pulled.is_some());
            run(vi, "call Is(g:log, ['before', 'after'])\n");
            types(vi, keys);
            assert!(vi.editor.pulled.is_none());
            run(vi, &format!("call Is(g:log, {log})\n"));
        }
        // The last of several opens, whoever asked for it.
        run(
            vi,
            "let g:log = []\nnnoremenu Other.Four :call add(g:log, 'four')<CR>\n",
        );
        types(vi, b":call Ask() | popup Other| call Ask()\rj\x1b");
        types(vi, b"j\r:call Ask() | popup Other\rj\r");
        let log = "['before', 'after', 'before', 'after', 'one', 'before', 'after', 'four']";
        run(vi, &format!("call Is(g:log, {log})\n"));
    });
}

#[test]
fn a_menu_of_a_timer_waits_for_the_pager_and_the_command_line() {
    with_menu("menu-pager", |vi, run| {
        run(vi, ASK);
        vi.frame(24, 80);
        for prompt in [false, true] {
            if prompt {
                types(vi, b":echo");
            } else {
                vi.print(&b"a line\n".repeat(99), 24);
            }
            run(vi, "let g:log = []\ncall timer_start(0, {-> Ask()})\n");
            vi.pass_time(&mut Vec::new());
            run(vi, "call Is(g:log, ['before', 'after'])\n");
            assert!(!vi.show_next_menu() && vi.editor.pulled.is_none());
            if prompt {
                types(vi, b"\x1b");
            } else {
                vi.pager = None;
            }
            types(vi, b"j\r");
            run(vi, "call Is(g:log, ['before', 'after', 'one'])\n");
        }
    });
}

#[test]
fn a_macro_has_the_keys_of_a_menu() {
    with_menu("menu-macro", |vi, run| {
        run(vi, ASK);
        types(vi, b"qa:call Ask()\rjj\rq");
        run(
            vi,
            "call Is(getreg('a'), \":call Ask()\\rjj\\r\")\n\
            call Is(g:log, ['before', 'after', 'two'])\n\
            let g:log = []\n",
        );
        types(vi, b"@a");
        assert!(vi.editor.pulled.is_none());
        run(vi, "call Is(g:log, ['before', 'after', 'two'])\n");
    });
}

#[test]
fn what_waits_for_a_menu_goes_with_it() {
    with_menu("menu-rest", |vi, run| {
        run(vi, ASK);
        let line = b":popup PopUp| call add(g:log, 'rest')\r";
        types(vi, line);
        types(vi, b"\x1b");
        run(vi, "call Is(g:log, ['rest'])\nlet g:log = []\n");
        types(vi, line);
        types(vi, b"\x03:popup PopUp\r\x1b");
        run(vi, "call Is(g:log, [])\n");
        // Keys that a timer types for itself leave the menu and what waits for it as they are.
        types(vi, line);
        run(
            vi,
            "call timer_start(0, {-> execute(\"normal! :s/o/0/c | let g:x = 1\\r\")})\n",
        );
        vi.pass_time(&mut Vec::new());
        run(vi, "call Is(g:log, [])\n");
        types(vi, b"\x1b");
        run(vi, "call Is(g:log, ['rest'])\nlet g:log = []\n");
        // The menu of a timer takes the place of another one.
        types(vi, line);
        run(vi, "call timer_start(0, {-> Ask()})\n");
        vi.pass_time(&mut Vec::new());
        types(vi, b"\x03:popup PopUp\r\x1b");
        assert!(vi.editor.pulled.is_none() && !vi.editor.has_more());
        run(vi, "call Is(g:log, ['before', 'after'])\n");
    });
}

#[test]
fn an_event_of_insert_mode_has_a_menu_of_that_mode() {
    with_menu("menu-insert", |vi, run| {
        run(vi, ASK);
        run(
            vi,
            "inoremenu PopUp.Word word\n\
            autocmd TextChangedI * ++once call Ask()\n",
        );
        // The event comes when no more keys wait.
        for key in [b"i", b"x"] {
            types(vi, key);
            vi.watch_rest(&mut Vec::new());
        }
        vi.show_next_menu();
        assert!(vi.inserting && vi.editor.pulled.is_some());
        types(vi, b"j\ry\x1b");
        run(
            vi,
            "call Is(g:log, ['before', 'after'])\n\
            call Is(getline(1), 'xwordyone')\n",
        );
    });
}

#[test]
fn where_no_menu_can_come_the_command_fails() {
    with_menu("menu-nowhere", |vi, run| {
        run(vi, ASK);
        run(vi, "set laststatus=2 statusline=%{Ask()}\n");
        vi.frame(24, 80);
        run(
            vi,
            "call Is(g:log[:2], ['before', 'E523', 'after'])\n\
            set statusline=\n\
            let g:log = []\n\
            nnoremap <expr> x Ask()\n",
        );
        types(vi, b"x");
        run(
            vi,
            "call Is(g:log, ['before', 'E523', 'after'])\n\
            let g:log = []\n",
        );
        types(vi, b"q:");
        vi.editor
            .command(
                b"call timer_start(0, {-> Ask()})",
                &mut std::io::empty(),
                &mut Vec::new(),
            )
            .unwrap();
        vi.pass_time(&mut Vec::new());
        types(vi, b"\r");
        run(vi, "call Is(g:log, ['before', 'E11', 'after'])\n");
        assert!(!vi.show_next_menu());
    });
}
