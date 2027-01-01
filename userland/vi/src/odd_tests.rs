//! Lists that somebody made anew meanwhile, words whose letters fold to longer or shorter ones,
//! texts of bytes that are no characters, and what the sandbox refuses.
use super::{tests::edit, Visual};
use std::{fs, path::Path};

/// Run a test with a text, and with a folder that is there for it.
pub(crate) fn with_file(name: &str, text: &[u8], test: impl FnOnce(&mut Visual, &Path)) {
    let dir = std::env::temp_dir().join(format!("vi-{name}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    test(
        &mut edit(text.strip_suffix(b"\n").unwrap_or(text), b""),
        &dir,
    );
    fs::remove_dir_all(&dir).unwrap();
}

/// Run a script in which Is(what, value) fails where these are not the same, and @/ is a folder.
pub(crate) fn holds(e: &mut Visual, dir: &Path, lines: &str) {
    const IS: &str = "function! Is(what, value)\n\
        if type(a:what) != type(a:value) || a:what !=# a:value\n\
        call writefile([string(a:what), string(a:value)], '@/wrong')\n\
        throw 'wrong'\n\
        endif\n\
        endfunction\n\
        function! Fails(command, error)\n\
        let error = a:command . ' does not fail'\n\
        try\n\
        execute a:command\n\
        catch\n\
        let error = matchstr(v:exception, 'E\\d\\+')\n\
        endtry\n\
        call Is(error, a:error)\n\
        endfunction\n";
    let script = [IS, lines]
        .concat()
        .replace("@/", &format!("{}/", dir.display()));
    fs::write(dir.join("script"), script).unwrap();
    let mut said = Vec::new();
    let ran = e.run_quietly(
        format!("source {}", dir.join("script").display()).as_bytes(),
        &mut said,
    );
    let wrong = fs::read_to_string(dir.join("wrong"));
    let said = String::from_utf8_lossy(&said);
    assert!(ran.is_ok() && wrong.is_err(), "{ran:?} {wrong:?} {said}");
}

#[test]
fn a_list_that_an_event_makes_shorter_is_read_as_it_is() {
    with_file("shorter", b"one\n", |e, dir| {
        for name in ["a", "b", "c"] {
            fs::write(dir.join(name), format!("{name} one\n")).unwrap();
        }
        holds(
            e,
            dir,
            "edit! @/a\n\
            call setqflist(map(['a', 'b', 'c'], '{\"filename\": \"@/\" . v:val, \"lnum\": 1}'))\n\
            au BufWritePost * call setqflist([{'filename': '@/a', 'lnum': 1}])\n\
            call Fails('cdo s/one/two/ | update', 'E553')\n\
            call Is(readfile('@/a')[0], 'a two')\n\
            call Fails('cnext', 'E553')\n\
            silent cc\n\
            au! BufWritePost\n\
            au BufWritePost * call setqflist([], 'r')\n\
            call setqflist(map(['a', 'b', 'c'], '{\"filename\": \"@/\" . v:val, \"lnum\": 1}'))\n\
            silent! cdo s/two/one/ | update\n\
            call Is(readfile('@/a')[0], 'a one')\n",
        );
    });
}

#[test]
fn blank_lines_that_do_not_count_take_no_line_along() {
    with_file("blank", b"", |e, dir| {
        // Measured, all of them.
        holds(
            e,
            dir,
            "let b = {'iblank': 1, 'output': 'indices'}\n\
            call Is(map(diff(['x', '', '', 'b'], ['y', 'b'], b), 'v:val.from_count'), [3])\n\
            for c in range(4)\n\
            for [f, t] in [[['x','c','','','','','d','y'], ['a','c','d','b']],\n\
            \\ [['x', '', '', 'b'], ['y', 'b']], [['', '', 'b'], ['b', 'x']]]\n\
            call diff(f, t, {'iblank': 1, 'context': c})\n\
            call diff(t, f, {'iblank': 1, 'context': c})\n\
            endfor\n\
            endfor\n",
        );
    });
}

#[test]
fn a_letter_that_folds_to_a_longer_one_keeps_its_place() {
    let aff = "SET UTF-8\nCOMPOUNDFLAG c\nCOMPOUNDMIN 2\n\
        FOL  abcdefghijklmnopqrstuvwxyzäöüåß\n\
        LOW  abcdefghijklmnopqrstuvwxyzäöüåß\n\
        UPP  ABCDEFGHIJKLMNOPQRSTUVWXYZÄÖÜÅẞ\n";
    with_file("folded", b"", |e, dir| {
        fs::create_dir(dir.join("spell")).unwrap();
        fs::write(dir.join("xx.aff"), aff).unwrap();
        fs::write(dir.join("xx.dic"), "4\ngroß/c\nstraße/c\nkil/c\nång/c\n").unwrap();
        holds(
            e,
            dir,
            "set rtp=@/\n\
            silent mkspell! @/spell/xx @/xx\n\
            set spell spelllang=xx spellcapcheck=\n\
            call Is(spellbadword('großstraße')[0], '')\n\
            call Is(spellbadword('GROẞSTRAẞE')[0], '')\n\
            call Is(spellbadword('so GROẞSTRAẞEx')[0], 'so')\n\
            call Is(spellbadword('GROẞSTRAẞEx')[0], 'GROẞSTRAẞEx')\n\
            call spellsuggest('GROẞSTRAẞx', 1)\n\
            call spellbadword(\"\\u212a\\u212b\\u0130gro\u{1e9e}\\u212a stra\\u212b\")\n\
            call spellsuggest(\"\\u212a\\u212b\\u0130gro\u{1e9e}\\u212a\")\n",
        );
    });
}

#[test]
fn a_word_with_bytes_that_are_no_characters_keeps_its_place() {
    with_file("no-characters", b"", |e, dir| {
        fs::create_dir(dir.join("spell")).unwrap();
        fs::write(dir.join("words"), "cafés\ncaf\nParis\nin\nteh\nthe\n").unwrap();
        holds(
            e,
            dir,
            "set rtp=@/\n\
            silent mkspell! @/spell/xx @/words\n\
            set spell spelllang=xx spellcapcheck=\n\
            call Is(spellbadword(\"in ca\\xe9s in\")[0], \"ca\\xe9s\")\n\
            for w in [\"ca\\xe9s\", \"\\xe9\", \"ca\\xe9\\xe9\\xe9s in\", \"\\xe9\\xe9ca\"]\n\
            call spellsuggest(w)\n\
            call setline(1, w . ' in Paris')\n\
            call cursor(1, 1)\n\
            silent! normal! 1z=\n\
            call Is(getline(1)[-6:], ' Paris')\n\
            endfor\n",
        );
    });
}

#[test]
fn a_word_is_put_everywhere_only_where_it_is_one_and_the_text_can_change() {
    with_file("everywhere", b"", |e, dir| {
        fs::create_dir(dir.join("spell")).unwrap();
        fs::write(dir.join("words"), "the\nword\ndon't\n").unwrap();
        // Measured.
        holds(
            e,
            dir,
            "set rtp=@/\n\
            silent mkspell! @/spell/xx @/words\n\
            set spell spelllang=xx spellcapcheck=\n\
            call setline(1, ['teh', '“teh” ateh teha éteh tehé teh_ teh2 teh-teh', 'x'])\n\
            normal! 1z=\n\
            silent! spellrepall\n\
            call Is(getline(1), 'the')\n\
            call Is(getline(2), '“the” ateh teha éteh tehé teh_ teh2 the-the')\n\
            call setline(3, 'teh')\n\
            setlocal nomodifiable\n\
            call Fails('spellrepall', 'E21')\n\
            call Is(getline(3), 'teh')\n",
        );
    });
}

#[test]
fn a_syntax_file_that_clears_all_leaves_the_clusters_of_the_others() {
    with_file("clears", b"", |e, dir| {
        fs::create_dir(dir.join("s")).unwrap();
        let a = "syn include @B s/b.vim\nsyn match Foo /x/\n";
        fs::write(dir.join("s/a.vim"), a).unwrap();
        fs::write(dir.join("s/b.vim"), "syntax clear\nsyn match Bar /y/\n").unwrap();
        holds(
            e,
            dir,
            "set rtp=@/\n\
            syn include @A s/a.vim\n\
            syn match Baz /z/ contains=@A\n\
            call Is(execute('syn list') =~ 'Bar\\_.*Foo\\_.*Baz\\|Foo\\_.*Bar\\_.*Baz', 1)\n",
        );
    });
}

#[test]
fn the_sandbox_has_an_answer_for_each_function_that_acts_outside() {
    with_file("answers", b"one\ntwo\n", |e, dir| {
        holds(
            e,
            dir,
            "let g:x = 0\n\
            for f in ['ch_status(1)', 'ch_sendraw(1, \"x\")', 'ch_close(1)', 'job_stop(1)',\n\
            \\ 'job_info()', 'term_sendkeys(1, \"x\")', 'term_list()', 'timer_stopall()',\n\
            \\ 'timer_start(1, \"Is\")', 'popup_create(\"x\", {})', 'popup_clear()',\n\
            \\ 'setreg(\"a\", 1)', 'setline(1, 1)', 'win_gotoid(1000)', 'bufnr(\"new\", 1)',\n\
            \\ 'prop_type_add(\"t\", {})', 'listener_add(\"Is\")', 'input(1)', 'chdir(\"/\")']\n\
            call Fails('sandbox let g:x = ' . f, 'E48')\n\
            endfor\n\
            sandbox let g:x = add([1], 2) + [line('$'), search('two', 'n'), bufnr('%')]\n\
            call Is(g:x, [1, 2, 2, 2, 1])\n\
            call Fails('sandbox hide', 'E48')\n",
        );
    });
}
