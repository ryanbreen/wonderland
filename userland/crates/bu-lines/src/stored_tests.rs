//! What scripts keep for later: code of the sandbox, values that hold each other, and items that
//! something waits for. And what they read and write, where only what comes before counts.
use super::{
    cycles,
    tests::{printed, run, runs, with_file},
    Editor,
};
use std::{fs, path::Path};

/// Do something in the sandbox and use it outside, and do the same without the sandbox, where it
/// has to make a file.
fn stays_in_sandbox(name: &str, make: &str, takes: &str) {
    for sandbox in [true, false] {
        with_file("sandbox", b"one\ntwo\nthree\n", |e, dir| {
            let out = dir.join("out");
            let put = |text: &str| {
                let call = format!("system('echo x >> {}')", out.display());
                text.replace("CALL", &call)
                    .replace("CODE", &call.replace(' ', "\\ "))
            };
            let made = dir.join("made");
            fs::write(&made, put(make)).unwrap();
            let way = if sandbox { "sandbox " } else { "" };
            let result = run(e, format!("{way}source {}", made.display()));
            assert_eq!(
                result,
                Ok(()),
                "{name}: {}",
                e.explain(result.err().unwrap_or("")).escape_ascii()
            );
            assert!(!out.exists(), "{name} ran at once");
            let used = dir.join("used");
            fs::write(&used, put(takes)).unwrap();
            let _ = run(e, format!("source {}", used.display()));
            for option in ["statusline", "rulerformat", "tabline", "titlestring"] {
                let _ = e.format_now(option);
            }
            e.update_folds();
            e.fold_text(1);
            assert_eq!(out.exists(), !sandbox, "{name}, in the sandbox: {sandbox}");
        });
    }
}

/// Each place that keeps code, and each way to run it.
#[test]
fn code_of_the_sandbox_runs_there_later_too() {
    let function = "function! Kept(...)\ncall CALL\nreturn 1\nendfunction\n";
    for (name, make, takes) in [
        ("a function", function, "call Kept()"),
        ("its name", function, "call call('Kept', [])"),
        (
            "its name as a value",
            function,
            "let g:V = function('Kept')\ncall g:V()",
        ),
        (
            "a function of map()",
            function,
            "call map([1], function('Kept'))",
        ),
        (
            "a function of sort()",
            function,
            "call sort([1, 2], 'Kept')",
        ),
        ("a function in an expression", function, "echo 1 + Kept()"),
        (
            "a function of :defer",
            function,
            "function! F()\ndefer Kept()\nendfunction\ncall F()",
        ),
        (
            "a mapping to it",
            function,
            "nnoremap <expr> Q Kept()\ncall eval('Kept()')",
        ),
        (
            "an event with it",
            function,
            "autocmd User X call Kept()\ndoautocmd User X",
        ),
        ("a command with it", function, "command! Q call Kept()\nQ"),
        ("a lambda", "let g:V = {-> CALL}", "call g:V()"),
        (
            "a lambda with arguments",
            "let g:V = {-> CALL}",
            "let g:W = function(g:V, [1])\ncall g:W()",
        ),
        (
            "a lambda in values",
            "let g:V = [{'a': {-> CALL}}]",
            "call deepcopy(g:V)[0].a()",
        ),
        (
            "a lambda for substitute()",
            "let g:V = {m -> CALL}",
            "call substitute('a', 'a', g:V, '')",
        ),
        (
            "a method",
            "let g:d = {}\nfunction g:d.f()\ncall CALL\nendfunction",
            "call g:d.f()",
        ),
        (
            "a method of another",
            "let g:d = {}\nfunction g:d.f()\ncall CALL\nendfunction",
            "let g:e = {'f': g:d.f}\ncall g:e.f()",
        ),
        (
            "a function of the editor",
            "let g:V = function('eval', [\"CALL\"])",
            "call g:V()",
        ),
        (
            "the same without arguments",
            "let g:V = function('eval')",
            "call g:V(\"CALL\")",
        ),
        (
            "foldexpr",
            "set foldmethod=expr\nlet &foldexpr = \"CALL\"",
            "",
        ),
        (
            "foldexpr of :set",
            "set foldmethod=expr\nset foldexpr=CODE",
            "",
        ),
        (
            "foldexpr of a window",
            "setlocal foldmethod=expr\nlet &l:foldexpr = \"CALL\"",
            "",
        ),
        (
            "foldexpr that a script gives back",
            "set foldmethod=expr\nlet &foldexpr = \"CALL\"",
            "let g:x = &foldexpr\nset foldexpr=0\nlet &foldexpr = g:x",
        ),
        (
            "foldexpr with more after it",
            "set foldmethod=expr\nlet &foldexpr = \"CALL\"",
            "let &foldexpr .= ' .. 1'",
        ),
        (
            "foldexpr with more of :set",
            "set foldmethod=expr\nlet &foldexpr = \"CALL\"",
            "set foldexpr+=\\ ..\\ 1",
        ),
        ("foldtext", "let &foldtext = \"CALL\"", "1,2fold"),
        ("statusline", "let &statusline = \"%{CALL}\"", ""),
        ("statusline as a whole", "let &statusline = \"%!CALL\"", ""),
        (
            "statusline of :setlocal",
            "let &l:statusline = \"%{CALL}\"",
            "",
        ),
        (
            "statusline with the same for all",
            "let &l:statusline = \"%{CALL}\"",
            "execute 'setglobal statusline=' .. escape(&l:statusline, ' \\')",
        ),
        (
            "foldexpr with the same for all",
            "setlocal foldmethod=expr\nlet &l:foldexpr = \"CALL\"",
            "execute 'setglobal foldexpr=' .. escape(&l:foldexpr, ' \\')",
        ),
        (
            "foldtext with the same for all",
            "let &l:foldtext = \"CALL\"",
            "execute 'setglobal foldtext=' .. escape(&l:foldtext, ' \\')\n1,2fold",
        ),
        ("rulerformat", "let &rulerformat = \"%{CALL}\"", ""),
        ("tabline", "let &tabline = \"%!CALL\"", ""),
        ("titlestring", "let &titlestring = \"%{CALL}\"", ""),
    ] {
        stays_in_sandbox(name, make, takes);
    }
}

/// The value for all and that of a window or a file have a mark each, and a copy takes it along.
#[test]
fn each_value_of_an_option_has_its_own_mark() {
    with_file("marks", b"one\n", |e, _| {
        for option in ["statusline", "foldexpr", "foldtext"] {
            let mut is = |line: &str, here: bool, all: bool| {
                run(e, line.replace("OPT", option)).unwrap();
                assert_eq!(e.has_boxed(option), here, "{line}: {option}");
                // What a window without a value of its own would get.
                let own = e.local();
                run(e, format!("set {option}<")).unwrap();
                assert_eq!(e.has_boxed(option), all, "{line}: {option} for all");
                e.set_local(own);
                assert_eq!(e.has_boxed(option), here, "{line}: {option} again");
            };
            is("set OPT=1", false, false);
            is("sandbox setlocal OPT=1", true, false);
            is("setglobal OPT=1", true, false);
            is("setlocal OPT=1", false, false);
            is("sandbox setglobal OPT=1", false, true);
            is("setlocal OPT=1", false, true);
            is("setlocal OPT+=2", false, true);
            is("setlocal OPT<", true, true);
            is("setglobal OPT=1", true, false);
            is("setlocal OPT+=2", true, false);
            is("set OPT<", false, false);
            is("sandbox set OPT=1", true, true);
            // Another window, and another file.
            let window = e.window_options();
            run(e, format!("set {option}=1")).unwrap();
            assert!(!e.has_boxed(option), "{option}");
            e.set_window_options(&window);
            assert_eq!(
                e.has_boxed(option),
                option != "statusline",
                "{option} of a window"
            );
            run(e, format!("sandbox setlocal {option}=1")).unwrap();
            let window = e.window_options();
            run(e, format!("set {option}=1")).unwrap();
            e.set_window_options(&window);
            assert!(e.has_boxed(option), "{option} of a window");
            run(e, format!("set {option}&")).unwrap();
            assert!(!e.has_boxed(option), "{option} as it is at first");
            run(e, format!("sandbox setglobal {option}=1")).unwrap();
            run(e, "enew!").unwrap();
            assert!(e.has_boxed(option), "{option} of a new file");
            run(e, format!("set {option}&")).unwrap();
        }
    });
}

#[test]
fn a_deferred_call_of_the_sandbox_runs_there() {
    for (way, count) in [("sandbox ", 0), ("", 1)] {
        with_file("deferred", b"one\n", |e, dir| {
            let out = dir.join("out");
            let lines = format!(
                "function! F()\n\
                {way}defer writefile(['x'], '{0}')\n\
                {way}defer system('echo x > {0}')\n\
                endfunction\n\
                silent! call F()\n",
                out.display()
            );
            runs(e, dir, &lines);
            assert_eq!(usize::from(out.exists()), count);
        });
    }
}

/// The other places that keep code take none there.
#[test]
fn the_sandbox_keeps_no_commands_for_later() {
    with_file("refuses", b"one\n", |e, _| {
        for line in [
            "nnoremap Q :let g:x = 1<CR>",
            "map Q x",
            "inoremap <expr> Q F()",
            "iabbreviate Q x",
            "autocmd User X let g:x = 1",
            "command! Q let g:x = 1",
            "execute 'nnoremap Q x'",
            "silent! autocmd User X let g:x = 1",
            "call feedkeys('x')",
            "call setline(1, 'x')",
            "call setbufvar(1, '&foldexpr', 'x')",
            "1delete",
            "set shell=x",
        ] {
            let result = run(e, format!("sandbox {line}"));
            assert!(
                result.is_err_and(|error| error.starts_with("E48")),
                "{line}: {result:?}"
            );
        }
        assert_eq!(
            printed(e, "echo maparg('Q', 'n') exists(':Q') exists('g:x')"),
            " 0 0\n"
        );
        assert_eq!(e.buffer.bytes(), b"one\n");
        // What the user gives takes the place of what the sandbox gave.
        run(e, "sandbox let &statusline = '%{1}'").unwrap();
        assert!(e.has_boxed("statusline"));
        run(e, "set statusline=%{1}").unwrap();
        assert!(!e.has_boxed("statusline"));
    });
}

/// How many lists and dictionaries that can hold themselves are left after some lines.
fn left(e: &mut Editor, dir: &Path, lines: &str) -> usize {
    runs(e, dir, lines);
    cycles::collect();
    cycles::known()
}

#[test]
fn values_that_hold_each_other_go_when_nothing_else_holds_them() {
    with_file("cycles", b"one\n", |e, dir| {
        let kinds = [
            "let l = []\ncall add(l, l)",
            "let d = {}\nlet d.d = d",
            "let [l, m] = [[], []]\nlet l += [m]\nlet m += [{'a': [l]}]",
            "let l = [0, 1]\nlet l[1:] = [l]",
            "let l = [0]\ncall map(l, {-> l})",
            "let l = [[]]\ncall extend(l[0], [l])",
            "let l = []\ncall insert(l, {'l': l})",
            "let d = {'n': 0}\ncall extend(d, {'n': d})",
            "let d = {}\nlet d.f = {-> d}",
            "let d = {}\nlet G = {-> d}\nlet d.f = function(G, [G])",
            "let d = {}\nfunction d.f() closure\nreturn d\nendfunction",
            "let d = {'l': []}\nlet d.f = function('get', [d.l], d)\nlet d.l += [d.f]",
            "let l = [{-> l}, {-> s:}]\nlet m = deepcopy([l, l])\nlet m[0][0] = m",
        ];
        // The memory that other tests take is no reason to look at them between two lines.
        cycles::grew(u64::MAX);
        let start = left(e, dir, "");
        for lines in kinds {
            let lines = format!(
                "function! F()\n{lines}\nendfunction\nfor i in range(20)\ncall F()\nendfor\n"
            );
            runs(e, dir, &lines);
            assert!(cycles::known() >= start + 20, "{lines}");
            let count = cycles::collect();
            assert!((20..=200).contains(&count), "{count} for {lines}");
            assert!(
                cycles::known() <= start + 1,
                "{} for {lines}",
                cycles::known()
            );
        }
    });
}

#[test]
fn values_that_something_holds_stay() {
    with_file("held", b"one\n", |e, dir| {
        // A variable, a list that an expression works with, a loop, an argument, a function
        // that runs, and a function that nothing but a dictionary has.
        let lines = "let g:l = [1]\n\
            call add(g:l, g:l)\n\
            function! Ring(n)\n\
            let d = {'n': a:n}\n\
            let d.f = {-> d.n}\n\
            let d.d = d\n\
            return d\n\
            endfunction\n\
            let g:out = [[Ring(1), garbagecollect()][0].d.d.f()]\n\
            for d in [Ring(2), Ring(3)]\n\
            call garbagecollect()\n\
            let g:out += [d.d.f()]\n\
            endfor\n\
            unlet d\n\
            let g:out += map([Ring(4)], {_, d -> [garbagecollect(), d.d.f()][1]})\n\
            function! In()\n\
            let [a, F] = [Ring(5), Ring(6).d.f]\n\
            let l = [a, F]\n\
            let l += [l]\n\
            call garbagecollect()\n\
            return [a.d.f(), F(), len(l[2][2])]\n\
            endfunction\n\
            let g:out += In()\n\
            let g:F = Ring(7).f\n\
            call garbagecollect()\n\
            let g:out += [g:F(), len(g:l[1][1])]\n\
            let b:d = Ring(8)\n\
            let g:G = function('get', [Ring(9), 'n'])\n\
            call garbagecollect()\n\
            let g:out += [b:d.d.f(), g:G()]\n";
        runs(e, dir, lines);
        assert_eq!(
            printed(e, "echo g:out"),
            "[1, 2, 3, 4, 5, 6, 3, 7, 2, 8, 9]\n"
        );
        run(e, "unlet g:l g:F g:G b:d").unwrap();
        assert!(cycles::collect() > 4);
    });
}

/// Nobody has to ask for it.
#[test]
fn a_script_that_makes_many_of_them_does_not_grow() {
    with_file("many", b"one\n", |e, dir| {
        let lines = "let g:n = 0\n\
            for i in range(20000)\n\
            let l = [i]\n\
            call add(l, l)\n\
            endfor\n";
        runs(e, dir, lines);
        assert!(cycles::known() < 2100, "{}", cycles::known());
        // A chain of them that is very deep goes too.
        let deep = "let l = []\n\
            let m = l\n\
            for i in range(100000)\n\
            let l = [l]\n\
            endfor\n\
            call add(m, l)\n\
            unlet l m\n";
        assert!(left(e, dir, deep) < 10);
    });
}

/// An argument that says nothing known is an error before anything happens to a file.
#[test]
fn a_wrong_argument_touches_no_file() {
    with_file("flags", b"one\n", |e, dir| {
        let kept = dir.join("kept");
        fs::write(&kept, "kept\n").unwrap();
        let name = format!("'{}'", kept.display());
        let new = format!("'{}'", dir.join("new").display());
        for (call, error) in [
            (format!("writefile(['x'], {name}, 'A')"), "E475"),
            (format!("writefile(['x'], {name}, 'aX')"), "E475"),
            (format!("writefile(['x'], {name}, 'D')"), "E193"),
            (format!("writefile([{{}}], {name})"), "E731"),
            (format!("writefile('x', {name})"), "E475"),
            (format!("writefile(['x'], {new}, 'q')"), "E475"),
            (format!("readfile({name}, 'x')"), "E475"),
            (format!("mkdir({new}, 'P')"), "E475"),
            (format!("mkdir({new}, 'pX')"), "E475"),
            (format!("delete({name}, 'rfd')"), "E15"),
            (format!("rename({name}, [])"), "E730"),
            (format!("filecopy({name}, {{}})"), "E1174"),
            (format!("setfperm({name}, 'rw')"), "E475"),
        ] {
            let result = run(e, format!("call {call}"));
            assert!(
                result.is_err_and(|e| e.starts_with(error)),
                "{call}: {result:?}"
            );
            assert_eq!(fs::read(&kept).unwrap(), b"kept\n", "{call}");
            assert!(!dir.join("new").exists(), "{call}");
        }
    });
}

/// readfile() gives the same lines as if it read all of the file, whatever it leaves out.
#[test]
fn the_lines_of_a_file_are_those_of_all_of_it() {
    with_file("lines", b"one\n", |e, dir| {
        let long: String = (0..400_000)
            .map(|n| format!("{n}{}", "\n".repeat(n % 3)))
            .collect();
        let bytes = "\u{feff}\u{feff}a\r\nb\r\r\n\n\u{feff}c\0\n".repeat(3);
        for text in [
            "",
            "\n",
            "a",
            "a\n",
            "a\nb",
            "\u{feff}",
            &bytes,
            &long,
            &long[..70_000],
        ] {
            fs::write(dir.join("read"), text).unwrap();
            let lines = format!(
                "let g:wrong = []\n\
                for g:how in ['', 'b']\n\
                let g:all = readfile('{0}', g:how)\n\
                let g:n = len(g:all)\n\
                for g:most in [0, 1, 2, 3, 7, g:n - 1, g:n, g:n + 1, 99999999]\n\
                let g:first = g:most > 0 ? g:all[: g:most - 1] : []\n\
                let g:last = g:most >= g:n ? g:all : g:most > 0 ? g:all[-g:most :] : []\n\
                if g:most >= 0 && readfile('{0}', g:how, g:most) != g:first\n\
                let g:wrong += [[g:how, g:most]]\n\
                endif\n\
                if g:most > 0 && readfile('{0}', g:how, -g:most) != g:last\n\
                let g:wrong += [[g:how, -g:most]]\n\
                endif\n\
                endfor\n\
                endfor\n",
                dir.join("read").display()
            );
            runs(e, dir, &lines);
            assert_eq!(printed(e, "echo g:wrong"), "[]\n", "{} bytes", text.len());
        }
        // This one has no end, and its lines do not either.
        assert_eq!(
            printed(e, "echo len(readblob('/dev/zero', 0, 100000))"),
            "100000\n"
        );
    });
}

/// A FIFO gives what somebody writes to it, and what is not asked for stays there.
#[test]
fn a_pipe_is_read_as_far_as_it_is_asked_for() {
    with_file("pipe", b"one\n", |e, dir| {
        let pipe = dir.join("pipe");
        let status = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(status.unwrap().success());
        for (call, text) in [
            (
                format!("readfile('{}', '', 2)", pipe.display()),
                "['a', 'b']\n",
            ),
            (
                format!("readfile('{}')", pipe.display()),
                "['a', 'b', 'c']\n",
            ),
            (
                format!("readblob('{}')", pipe.display()),
                "0z610A620A.630A\n",
            ),
        ] {
            let name = pipe.clone();
            let writer = std::thread::spawn(move || {
                let mut file = fs::OpenOptions::new().write(true).open(name).unwrap();
                for line in ["a\n", "b\n", "c\n"] {
                    // The reader has gone after the second line.
                    let _ = std::io::Write::write_all(&mut file, line.as_bytes());
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
            });
            assert_eq!(printed(e, &format!("echo {call}")), text);
            writer.join().unwrap();
        }
        let reader = std::thread::spawn(move || fs::read(pipe).unwrap());
        run(
            e,
            format!(
                "call writefile(['x', 'y'], '{}')",
                dir.join("pipe").display()
            ),
        )
        .unwrap();
        assert_eq!(reader.join().unwrap(), b"x\ny\n");
    });
}

/// What compares the items of a list cannot change it, so that nothing of that gets lost.
#[test]
fn a_list_stays_as_it_is_while_it_is_sorted() {
    with_file("sorted", b"one\n", |e, dir| {
        for change in [
            "call add(g:l, 9)",
            "call remove(g:l, 0)",
            "let g:l[0] = 9",
            "let g:l[0:1] = [8, 9]",
            "let g:l += [9]",
            "unlet g:l[0]",
            "call sort(g:l)",
            "call reverse(g:l)",
            "call map(g:l, 'v:val + 1')",
            "call filter(g:l, 0)",
            "call extend(g:l, [9])",
            "call insert(g:l, 9)",
            "unlockvar! g:l\ncall add(g:l, 9)",
        ] {
            for way in ["sort", "uniq"] {
                let lines = format!(
                    "let g:l = [2, 2, 3, 1]\n\
                    let g:said = ''\n\
                    function! F(a, b)\n\
                    {change}\n\
                    return a:a - a:b\n\
                    endfunction\n\
                    try\n\
                    call {way}(g:l, 'F')\n\
                    catch\n\
                    let g:said = matchstr(v:exception, 'E\\d\\+')\n\
                    endtry\n\
                    let g:l += [4]\n"
                );
                runs(e, dir, &lines);
                assert_eq!(
                    printed(e, "echo g:said g:l"),
                    "E741 [2, 2, 3, 1, 4]\n",
                    "{way}: {change}"
                );
            }
        }
    });
}

/// One :let or :const writes to none of its targets if one of them cannot be changed. Measured:
/// a value that an option does not take stops it only there.
#[test]
fn one_target_that_cannot_change_keeps_the_others() {
    with_file("targets", b"one\n", |e, dir| {
        for (line, error) in [
            ("const [new, old] = [1, 3]", "E995"),
            ("const [new, new] = [1, 3]", "E995"),
            ("const [new; old] = [1, 3]", "E995"),
            ("let [new, fixed] = [1, 3]", "E741"),
            ("let [new, old, v:version] = [1, 3, 4]", "E46"),
            ("let [old, l[0], l[1]] = [7, 8, 9]", "E741"),
            ("let [old, l[0], l[7]] = [7, 8, 9]", "E684"),
            ("let [old, d.new, d.fixed] = [7, 8, 9]", "E741"),
            ("let [new, &nosuch] = [7, 8]", "E355"),
            ("let [old, nosuch] += [7, 8]", "E121"),
            ("let [new, @a] = [7, []]", "E730"),
            ("let [new, nosuch.x] = [7, []]", "E121"),
            ("let l[0:1] = [8, 9]", "E741"),
            ("for [new, fixed] in [[1, 2]]\nendfor", "E741"),
        ] {
            let lines = format!(
                "function! F()\n\
                let [old, fixed, l, d] = [1, 2, [3, 4, 5], {{'fixed': 6}}]\n\
                lockvar fixed l[1] d.fixed\n\
                let said = ''\n\
                try\n\
                {line}\n\
                catch\n\
                let said = matchstr(v:exception, 'E\\d\\+')\n\
                endtry\n\
                return [said, exists('new'), islocked('new'), old, islocked('old'), fixed, l, d]\n\
                endfunction\n\
                let g:out = F()\n"
            );
            runs(e, dir, &lines);
            assert_eq!(
                printed(e, "echo g:out"),
                format!("['{error}', 0, -1, 1, 0, 2, [3, 4, 5], {{'fixed': 6}}]\n"),
                "{line}"
            );
        }
        let lines = "let [g:q, g:q.a, g:q.a[0]] = [{}, [1, 2], 3]\n\
            let [g:l, g:l[0]] = [[5, 6], 9]\n";
        runs(e, dir, lines);
        assert_eq!(printed(e, "echo g:q g:l"), "{'a': [3, 2]} [9, 6]\n");
    });
}

/// b:changedtick is another number after each change, and a higher one.
#[test]
fn the_number_of_the_changes_only_grows() {
    with_file("ticks", b"one\ntwo\n", |e, _| {
        let tick = |e: &mut Editor| {
            printed(e, "echo b:changedtick")
                .trim()
                .parse::<i64>()
                .unwrap()
        };
        // On a screen :redo is no second :undo.
        e.ask = true;
        let mut last = tick(e);
        for line in [
            "1s/one/1/",
            "undo",
            "redo",
            "undo",
            "2d",
            "undo",
            "later 9",
            "earlier 9",
            "edit!",
        ] {
            run(e, line).unwrap();
            let now = tick(e);
            assert!(now > last, "{line}: {last}, {now}");
            last = now;
        }
        for line in [
            "1y",
            "set list",
            "write",
            "let g:x = getbufinfo(1)[0].changedtick",
        ] {
            run(e, line).unwrap();
        }
        assert_eq!(tick(e), last);
        assert_eq!(
            printed(e, "echo g:x getbufvar(1, 'changedtick')"),
            format!("{last} {last}\n")
        );
    });
}

#[test]
fn a_session_never_goes_over_a_file_that_somebody_else_made() {
    with_file("somebody", b"one\n", |e, dir| {
        for command in ["mksession", "mkview", "mkexrc", "mkvimrc"] {
            let name = dir.join(command);
            let made = |e: &mut Editor, bang| run(e, format!("{command}{bang} {}", name.display()));
            made(e, "").unwrap();
            fs::write(&name, "theirs").unwrap();
            made(e, "").unwrap_err();
            assert_eq!(fs::read(&name).unwrap(), b"theirs");
            made(e, "!").unwrap();
            assert_ne!(fs::read(&name).unwrap(), b"theirs");
        }
        // It came there after it was looked for.
        let late = dir.join("late");
        fs::write(&late, "theirs").unwrap();
        let name = std::os::unix::ffi::OsStrExt::as_bytes(late.as_os_str());
        e.write_script(name, false, b"ours").unwrap_err();
        assert_eq!(fs::read(&late).unwrap(), b"theirs");
    });
}
