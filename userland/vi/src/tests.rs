use super::*;
use bu_screen::Key;

#[test]
fn insert_margin_and_line_erase_keep_preexisting_text() {
    let mut vi = edit(b"old ", b":set wm=2\rA");
    vi.frame(5, 10);
    for b in b"ab cde" {
        vi.key(Key::Byte(*b), &mut io::sink());
    }
    assert_eq!(vi.editor.buffer.bytes(), b"old ab\ncde\n");
    let vi = edit(b"old", b"Aextra\x15new\x1b");
    assert_eq!(vi.editor.buffer.bytes(), b"oldnew\n");
}

#[test]
fn insert_shows_matching_delimiter_then_returns() {
    let mut vi = edit(b"(", b":set sm\rA)");
    assert_eq!(vi.frame(5, 10).2, 1);
    assert_eq!(vi.frame(5, 10).2, 3);
}

#[test]
fn argument_navigation_and_counted_macro() {
    let vi = edit(b"~\nword", b"\"aylj2@a");
    assert_eq!(vi.editor.buffer.bytes(), b"~\nWOrd\n");
}

#[test]
fn register_shapes_and_marks_follow_lines() {
    let vi = edit(b"a\xffz\nnext", b"lma\"ayl\"byyGp`a\"ap");
    assert_eq!(vi.editor.buffer.bytes(), b"a\xff\xffz\nnext\na\xffz\n");
}

#[test]
fn mappings_and_abbreviations() {
    let vi = edit(
        b"here",
        b":map qq A!\r:ab hw hello\rqq hw \x1b:unmap qq\r:una hw\rA hw \x1b",
    );
    assert_eq!(vi.editor.buffer.bytes(), b"here! hello  hw \n");
}

#[test]
fn line_undo_follows_the_line_that_became_current() {
    let deleted = edit(b"a\nb\nc", b"jddU");
    let opened = edit(b"a\nb", b"jOnew\x1bU");
    assert_eq!(deleted.editor.buffer.bytes(), b"a\nc\n");
    assert_eq!(opened.editor.buffer.bytes(), b"a\n\nb\n");
    let edited = edit(b"one", b"rXlrYU");
    assert_eq!(edited.editor.buffer.bytes(), b"one\n");
}

#[test]
fn shift() {
    let vi = edit(b"one\ntwo\nthree", b":set sw=2\r>>");
    assert_eq!(vi.editor.buffer.bytes(), b"  one\ntwo\nthree\n");
}

#[test]
fn find_replace_and_repeat() {
    let vi = edit(b"abcabc\nfoo", b"fb;rZ0Rxy\x1bJ");
    assert_eq!(vi.editor.buffer.bytes(), b"xycaZc foo\n");
}

#[test]
fn filter_preserves_bytes_and_undo() {
    let mut vi = edit(b"\xff\nkeep", b"!!printf 'head\\n'; cat\r");
    assert_eq!(vi.editor.buffer.bytes(), b"head\n\xff\nkeep\n");
    vi.editor.buffer.undo().unwrap();
    assert_eq!(vi.editor.buffer.bytes(), b"\xff\nkeep\n");
}

/// Measured with Vim: dot repeats the last command, also one that found nothing to do or that
/// changed the line again that another command of the same :normal had changed.
#[test]
fn dot_repeats_the_last_command_that_could_change_the_text() {
    for (keys, after) in [
        ("ox\x1bggX3Gll.", "abc\nx\noe\n"),
        ("ox\x1bggi\x1b3G.", "abc\nx\none\n"),
        ("ox\x1bgg\x013G.", "abc\nx\none\n"),
        (":norm! xrq\r2G.", "qc\nqne\n"),
        (":set fdm=marker\rxzfjzR2G.", "bc/* {{{ */\nne/* }}} */\n"),
    ] {
        let vi = edit(b"abc\none", keys.as_bytes());
        let text = vi.editor.buffer.bytes();
        assert_eq!(text, after.as_bytes(), "{keys:?}");
    }
}
/// Measured with Vim: gq makes the indent of a paragraph again.
#[test]
fn a_paragraph_gets_its_indent_of_tabs_or_of_blanks() {
    let text = b"            one two\n            three";
    for (options, after) in [
        ("", "\t    one two\nthree\n"),
        ("ai", "\t    one two\n\t    three\n"),
        ("ai et", "            one two\n            three\n"),
        ("pi", "            one two\nthree\n"),
    ] {
        let keys = format!(":set tw=20 {options}\r1Ggqj");
        let vi = edit(text, keys.as_bytes());
        assert_eq!(vi.editor.buffer.bytes(), after.as_bytes(), "{options}");
    }
}

#[test]
fn a_program_that_formats_lines_does_so_again_with_dot() {
    let vi = edit(b"one\ntwo\nthree\nfour", b":set fp=tr\\ a-z\\ A-Z\rgqjj.");
    assert_eq!(vi.editor.buffer.bytes(), b"ONE\nTWO\nTHREE\nFOUR\n");
}

#[test]
fn failed_filter_is_atomic() {
    let vi = edit(b"keep", b":%!printf partial; exit 1\r");
    assert_eq!(vi.editor.buffer.bytes(), b"keep\n");
    assert!(!vi.message.is_empty());
}

#[test]
fn ex_shell_repeats_history_inside_arguments() {
    let vi = edit(b"z", b":r !echo one\r:r !echo X ! \\! !\r");
    assert_eq!(vi.editor.buffer.bytes(), b"z\none\nX echo one ! echo one\n");
}

#[test]
fn selected_text_is_one_word_for_the_manual_program() {
    let path = std::env::temp_dir().join(format!("vi-manual-{}", std::process::id()));
    let text = br"it's; `x` $HOME 100%\\!# \\% \'";
    let keys = format!(":set kp=printf\\ \\\\%s\\ >{}\rv$hK", path.display());
    edit(text, keys.as_bytes());
    let got = std::fs::read(&path);
    let _ = std::fs::remove_file(&path);
    assert_eq!(got.unwrap(), text);
}

#[test]
fn filename_never_becomes_shell_syntax() {
    let mut ed = Editor::new(Options {
        ex: true,
        ..Default::default()
    });
    let name = b"a'$(printf BAD)\";\xff";
    ed.open(name, &mut io::sink()).unwrap();
    // The bytes of the name come back as they are, and not as latin1.
    ed.command(b"set bin", &mut io::empty(), &mut io::sink())
        .unwrap();
    ed.command(br#"r !printf '\%s' "%""#, &mut io::empty(), &mut io::sink())
        .unwrap();
    // What is read goes below the one empty line of a new text.
    assert_eq!(ed.buffer.line(2), Some(name.as_slice()));
}

/// How many cells a row of a frame has.
pub(super) fn cells(row: &[u8]) -> usize {
    let text = String::from_utf8_lossy(row);
    let (mut count, mut all) = (0, text.chars());
    while let Some(c) = all.next() {
        if c != '\x1b' {
            count += bu_lines::width_of(c).max(0) as usize;
            continue;
        }
        match all.next() {
            // A look, up to its letter.
            Some('[') => drop(all.find(|c| c.is_ascii_alphabetic())),
            Some(']') => drop(all.find(|c| *c == '\x07')),
            _ => {}
        }
    }
    count
}

#[test]
fn text_inside_a_line_ends_with_the_window() {
    let mut vi = edit(b"abcdefghijklmnopqrstuvwxyz", b"");
    let mut run = |line: &str| {
        let ran = vi.run_quietly(line.as_bytes(), &mut Vec::new());
        assert!(ran.is_ok(), "{line}: {ran:?}");
        let (rows, ..) = vi.frame(5, 20);
        for row in &rows {
            assert!(
                cells(row) <= 20,
                "{line}: {:?}",
                String::from_utf8_lossy(row)
            );
        }
        rows[0].clone()
    };
    run("set nowrap list listchars=extends:>");
    run("call prop_type_add('t', {})");
    for (text, row) in [
        ("ten cells.", "abcdefghijten cells>"),
        ("nine cell", "abcdefghijnine cell>"),
        ("and eleven.", "abcdefghijand eleve>"),
    ] {
        run("call prop_clear(1)");
        let shown = run(&format!(
            "call prop_add(1, 11, {{'type': 't', 'text': '{text}'}})"
        ));
        let shown = String::from_utf8_lossy(&shown).into_owned();
        assert_eq!(shown.replace("\x1b[1;34m", "").replace("\x1b[m", ""), row);
    }
    // Two cells for one that is there.
    run("set number signcolumn=yes foldcolumn=1 showbreak=>> listchars=extends:>,precedes:<");
    for text in ["日日日日日日日日日", "x日日日日日日日日日"] {
        for wrap in ["nowrap", "wrap", "nowrap nolist"] {
            run(&format!("set {wrap}"));
            run("call prop_clear(1)");
            run(&format!(
                "call prop_add(1, 7, {{'type': 't', 'text': '{text}'}})"
            ));
            run(&format!("call setline(1, '{text}{text}')"));
        }
        run("call setline(1, 'abcdefghijklmnopqrstuvwxyz')");
    }
}

#[test]
fn enter_below_the_entries_of_the_window_opens_the_last_one() {
    let mut vi = edit(b"a\nb\nc\nd", b"");
    for line in [
        "call setqflist(map([1, 2, 3], '{\"bufnr\": 1, \"lnum\": v:val}'))",
        "copen",
        "set modifiable",
        "call append('$', ['more', 'lines'])",
        "exe \"normal! G\\<CR>\"",
        "if getqflist({'idx': 0}).idx != 3 || line('.') != 3 | throw 'elsewhere' | endif",
    ] {
        let ran = vi.run_quietly(line.as_bytes(), &mut Vec::new());
        assert!(ran.is_ok(), "{line}: {ran:?}");
    }
}

#[test]
fn a_text_that_a_patch_made_is_not_lost_without_a_question() {
    let patch = std::env::temp_dir().join(format!("vi-patch-{}", std::process::id()));
    std::fs::write(&patch, "@@ -1,2 +1,2 @@\n one\n-two\n+2\n").unwrap();
    let mut vi = edit(b"one\ntwo", b"");
    let ran = vi.run_quietly(
        format!("diffpatch {}", patch.display()).as_bytes(),
        &mut Vec::new(),
    );
    std::fs::remove_file(&patch).unwrap();
    assert!(ran.is_ok(), "{ran:?}");
    assert_eq!(vi.editor.buffer.bytes(), b"one\n2\n");
    assert!(vi.editor.buffer.modified());
    assert!(vi.run_quietly(b"quit", &mut Vec::new()).is_err());
}

#[test]
fn an_event_for_a_time_without_keys_does_not_wait_for_a_timer_that_is_always_due() {
    let mut vi = edit(b"one", b"");
    for line in [
        "set updatetime=0",
        "let [g:timers, g:held] = [0, 0]",
        "autocmd CursorHold * let g:held += 1",
        "call timer_start(0, {-> execute('let g:timers += 1')}, {'repeat': -1})",
    ] {
        assert!(vi.run_quietly(line.as_bytes(), &mut Vec::new()).is_ok());
    }
    vi.touched();
    for _ in 0..3 {
        vi.pass_time(&mut Vec::new());
    }
    let is = b"if g:timers < 3 || g:held != 1 | throw 'waits' | endif";
    assert!(vi.run_quietly(is, &mut Vec::new()).is_ok());
}

pub(super) fn edit(text: &[u8], keys: &[u8]) -> Visual {
    let mut ed = Editor::new(Options {
        ex: true,
        ..Default::default()
    });
    ed.manual = MANUAL;
    ed.buffer
        .edit(
            0,
            0,
            text.split(|&b| b == b'\n')
                .map(bu_lines::Text::from)
                .collect(),
        )
        .unwrap();
    ed.buffer.focus(1);
    ed.buffer.finish();
    let mut vi = Visual::new(ed);
    for &b in keys {
        vi.key(
            match b {
                27 => Key::Escape,
                13 => Key::Enter,
                _ => Key::Byte(b),
            },
            &mut Vec::new(),
        );
    }
    vi
}

#[test]
fn undo_by_number_goes_there_and_back() {
    let text = |keys: &[u8]| edit(b"abcdefg", keys).editor.buffer.bytes();
    // The text itself is the first change here.
    assert_eq!(text(b"xxu:undo 2\r"), b"bcdefg\n");
    assert_eq!(text(b"xxx:undo 2\r:undo 4\r"), b"defg\n");
    assert_eq!(text(b"xxx:undo 1\r"), b"abcdefg\n");
    // The third change is undone for good, and the fourth comes after the second.
    assert_eq!(text(b"xxu$xu:undo 4\r"), b"bcdef\n");
}

#[test]
fn a_search_is_shown_as_it_is_typed_though_its_match_starts_lines_below() {
    let mut vi = edit(b"int f()\n{\n\n  word\n}", b":set is hls\r");
    for b in br"/{\n\s*\zsword" {
        vi.key(Key::Byte(*b), &mut io::sink());
        vi.frame(24, 80);
    }
    vi.key(Key::Enter, &mut io::sink());
    vi.frame(24, 80);
    assert_eq!((vi.pos.row, vi.pos.col), (1, 0));
    let vi = edit(b"int f()\n{\n  word\n}", b"/{\\n\\s*\\zsword\r");
    assert_eq!((vi.pos.row, vi.pos.col), (3, 2));
}

#[test]
fn a_look_behind_in_a_long_line_takes_no_time_for_each_byte_before_it() {
    let text = b"foo bar return; ".repeat(10_000);
    let mut vi = edit(&text, br"/\(foo\)\@<!return" as &[u8]);
    let start = std::time::Instant::now();
    vi.key(Key::Enter, &mut io::sink());
    vi.frame(24, 80);
    assert_eq!(vi.pos.col, 8);
    assert!(start.elapsed().as_secs() < 20);
}

#[test]
fn a_sign_moves_with_its_line_and_the_one_with_the_highest_priority_shows() {
    let mut vi = edit(
        b"one\ntwo\nthree",
        b":sign define low text=>\r:sign define high text=!!\r:sign place 1 line=2 name=low\r\
          :sign place 2 line=2 name=high priority=20\r:1d\r",
    );
    let first = |vi: &mut Visual| vi.frame(5, 20).0.swap_remove(0);
    let holds = |row: Vec<u8>, what: &[u8]| row.windows(what.len()).any(|part| part == what);
    assert!(holds(first(&mut vi), b"!!"));
    press(&mut vi, b":sign unplace 2\r");
    assert!(holds(first(&mut vi), b"> "));
    press(&mut vi, b"dd");
    vi.frame(5, 20);
    assert_eq!(vi.editor.buffer.bytes(), b"three\n");
}

#[test]
fn keys_that_ex_types_have_the_width_of_a_terminal() {
    let mut ed = edit(b"some words of a line\nand of another one", b"").editor;
    ed.typist = Some(Box::new(Visual::typist()));
    ed.command(b"1normal! gqj", &mut io::empty(), &mut io::sink())
        .unwrap();
    assert_eq!(
        ed.buffer.bytes(),
        b"some words of a line and of another one\n"
    );
}

#[test]
fn a_change_after_an_empty_line_counts_as_one() {
    // The empty line only gets a step in the undo history. Two tests cannot save in one
    // folder at once.
    let folder = std::env::temp_dir().join(format!("vi-touch-{}", std::process::id()));
    std::fs::create_dir(&folder).unwrap();
    let path = folder.join("doc");
    for (text, keys) in [
        (&b"\ntext"[..], &b">j"[..]),
        (b"\ntext", b"Vj>"),
        (b"\ntext", b":1,2>\r"),
        (b"text\n", b"yyGvp"),
        (b"text\n", b"ylGvp"),
        (b"\n\ntext", b":g/^/>\r"),
    ] {
        let mut vi = edit(text, b"");
        let save = [b":f ", path.as_os_str().as_bytes(), b"\r:w!\r"].concat();
        let mut press = |keys: &[u8]| {
            for &b in keys {
                let key = if b == b'\r' { Key::Enter } else { Key::Byte(b) };
                vi.key(key, &mut Vec::new());
            }
            vi.editor.buffer.modified()
        };
        assert!(!press(&save));
        press(keys);
        std::fs::remove_file(&path).unwrap();
        assert!(vi.editor.buffer.modified(), "{}", keys.escape_ascii());
        vi.key(Key::Byte(b'u'), &mut Vec::new());
        assert!(!vi.editor.buffer.modified(), "{}", keys.escape_ascii());
    }
    std::fs::remove_dir(folder).unwrap();
}

#[test]
fn an_arrow_is_no_character() {
    // From Vim: the key ends the command, and a selection stays.
    for (before, key, after, wanted) in [
        ("r", Key::Left, "", "abcdef"),
        ("2r", Key::Down, "", "abcdef"),
        ("r", Key::Backspace, "", "abcdef"),
        ("r", Key::Function(1), "x", "bcdef"),
        ("vlr", Key::Left, "", "abcdef"),
        ("vlr", Key::Left, "x", "cdef"),
        ("Vr", Key::Up, "", "abcdef"),
        ("df", Key::Right, "", "abcdef"),
        ("\"", Key::Up, "yyx", "bcdef"),
        ("q", Key::Up, "x", "bcdef"),
    ] {
        let mut vi = edit(b"abcdef", before.as_bytes());
        vi.key(key, &mut Vec::new());
        assert!(vi.recording.is_none());
        for b in after.bytes() {
            vi.key(Key::Byte(b), &mut Vec::new());
        }
        assert_eq!(
            vi.editor.buffer.line(1),
            Some(wanted.as_bytes()),
            "{before}"
        );
    }
}

#[test]
fn no_control_sequence_of_a_text_reaches_the_terminal() {
    let text = "a\u{9b}2Jb\u{85}".as_bytes();
    for (text, shown) in [(text, "a<9b>2Jb<85>"), (b"a\x9b2J\xff", "a<9b>2J<ff>")] {
        for keys in [&b""[..], b":set list\r"] {
            let mut vi = edit(text, keys);
            let line = crate::display::bare(&vi.frame(5, 40).0[0]);
            assert_eq!(line.strip_suffix(b"$").unwrap_or(&line), shown.as_bytes());
            vi.message = text.to_vec();
            assert!(vi.frame(5, 40).0[4].starts_with(shown.as_bytes()));
        }
    }
}

#[test]
fn a_block_to_the_line_ends_needs_no_text_for_short_lines() {
    // One line of 1 MB, and 20,000 empty lines beside it: 20 GB if each had its blanks.
    let mut text = vec![b'x'; 1 << 20];
    text.resize(text.len() + 20_000, b'\n');
    text.extend_from_slice(b"xy");
    let mut vi = edit(&text, b"l\x16G$y");
    let (rows, shape) = vi.editor.buffer.register(b'"').unwrap();
    let wide = bu_lines::RegisterShape::Block((1 << 20) - 1);
    assert_eq!((rows.len(), shape), (20_001, wide));
    assert!(rows[1].is(&rows[19_999]));
    vi.key(Key::Byte(b'P'), &mut Vec::new());
    assert_eq!(vi.message, b"Too much text");
    assert_eq!(vi.editor.buffer.bytes().len(), text.len() + 1);
}

#[test]
fn a_recorded_paste_and_a_recorded_character_are_not_keys() {
    let mut vi = edit(b"", b"qai");
    let pasted = b"\x80PEone\x80PE\x1bdd\xc3\x80PE";
    vi.key(Key::Paste(pasted.to_vec()), &mut Vec::new());
    for &b in b"\xc3\x80ku" {
        vi.key(Key::Byte(b), &mut Vec::new());
    }
    for key in [Key::Escape, Key::Byte(b'q'), Key::Byte(b'o'), Key::Escape] {
        vi.key(key, &mut Vec::new());
    }
    for b in *b"@a" {
        vi.key(Key::Byte(b), &mut Vec::new());
    }
    let line = [&pasted[..], b"\xc3\x80ku"].concat();
    assert_eq!(vi.editor.buffer.line(1), Some(&line[..]));
    assert_eq!(vi.editor.buffer.line(2), Some(&line[..]));
}

/// Measured in Vim: the text goes behind the blanks of the next line, and an empty line at the end
/// takes it.
#[test]
fn a_paste_over_lines_goes_where_the_deletion_leaves_the_cursor() {
    for (text, keys, pasted, left) in [
        ("one\ntwo\n\tthree", "Vj", "w", "\twthree\n"),
        ("one\ntwo\n\tthree", "Vj", "w\r", "\tw\nthree\n"),
        ("one\ntwo\n   \nfour", "Vj", "w", "  w \nfour\n"),
        ("zero\n\none\ntwo", "3GVj", "w", "zero\nw\n"),
        ("zero\n\tyes\none\ntwo", "3GVj", "w", "zero\n\tyes\nw\n"),
    ] {
        let mut vi = edit(text.as_bytes(), keys.as_bytes());
        vi.key(Key::Paste(pasted.into()), &mut Vec::new());
        let bytes = vi.editor.buffer.bytes();
        assert_eq!(String::from_utf8_lossy(&bytes), left, "{text:?}");
    }
}

#[test]
fn the_note_about_a_paste_shows_at_a_prompt() {
    for keys in [&b""[..], b"A", b":s/a", b"/a"] {
        let mut vi = edit(b"text", keys);
        let before = vi.frame(5, 60).0.pop();
        vi.say(PASTING);
        let shown = vi.frame(5, 60).0.pop().unwrap();
        assert!(shown.starts_with(PASTING.as_bytes()), "{keys:?}");
        vi.unsay();
        assert_eq!(vi.frame(5, 60).0.pop(), before);
    }
}

#[test]
fn quit_warning_does_not_authorize_discard_on_edit() {
    let vi = edit(b"keep", b"A changes\x1b:q\r:e another\r");
    assert_eq!(vi.editor.buffer.bytes(), b"keep changes\n");
    assert_eq!(
        vi.message,
        b"E37: No write since last change (add ! to override)"
    );
}

#[test]
fn failed_vertical_delete_leaves_the_last_line_alone() {
    let vi = edit(b"keep\nlast", b"Gdj");
    assert_eq!(vi.editor.buffer.bytes(), b"keep\nlast\n");
}

#[test]
fn dot_count_replaces_both_operator_and_motion_counts() {
    let vi = edit(b"a b c d e f g h", b"2d2w2.");
    assert_eq!(vi.editor.buffer.bytes(), b"g h\n");
}

#[test]
fn what_delete_takes_does_not_come_back_as_a_blank_of_a_wide_character() {
    // Measured. The first letter of each took one of the two columns, and ! is Delete here.
    for (text, keys, left) in [
        ("世", "gRx!\x08", "世\n"),
        ("世xyz", "gRx!!\x08", "世yz\n"),
        ("世界", "gRxy\x08!\x08", "世界\n"),
        ("世界", "gRx!", "x界\n"),
    ] {
        let mut vi = edit(text.as_bytes(), b"");
        for part in keys.split_inclusive('!') {
            press(&mut vi, part.trim_end_matches('!').as_bytes());
            if part.ends_with('!') {
                vi.key(Key::Delete, &mut io::sink());
            }
        }
        press(&mut vi, b"\x1b");
        assert_eq!(vi.editor.buffer.bytes(), left.as_bytes(), "{text} {keys:?}");
    }
}

#[test]
fn a_visual_put_replaces_the_selection_as_one_change() {
    let vi = edit(b"\xff\xe7\x95\x8c!\nabc", b"vlyj0vlpA!\x1buu\x12\x12");
    assert_eq!(
        vi.editor.buffer.bytes(),
        b"\xff\xe7\x95\x8c!\n\xff\xe7\x95\x8cc!\n"
    );
}

#[test]
fn a_sourced_file_is_one_change_also_when_it_asks() {
    // From Vim: :undo in the file takes back all that it did since the last answer began.
    let path = std::env::temp_dir().join(format!("vi-source-{}", std::process::id()));
    for (script, answers, after) in [
        ("1s/foo/bar/\n2d\nundo", "", "foo\nfoo\nfoo\n"),
        ("1s/foo/bar/\n2d", "u", "foo\nfoo\nfoo\n"),
        ("1s/foo/bar/c\n2d", "y", "bar\nfoo\n"),
        ("1s/foo/bar/c\n2d", "yu", "foo\nfoo\nfoo\n"),
        ("1s/foo/bar/c\n2d\nundo", "y", "foo\nfoo\nfoo\n"),
        ("1,2s/foo/bar/c\n2d\nundo", "yy", "bar\nfoo\nfoo\n"),
        ("1,2s/foo/bar/c\n2d\nundo", "yn", "bar\nfoo\nfoo\n"),
        ("1,2s/foo/bar/c\n2d\nundo", "nn", "foo\nfoo\nfoo\n"),
    ] {
        std::fs::write(&path, script).unwrap();
        let keys = format!(":so {}\r{answers}", path.display());
        let vi = edit(b"foo\nfoo\nfoo", keys.as_bytes());
        assert_eq!(
            vi.editor.buffer.bytes(),
            after.as_bytes(),
            "{script:?} {answers}"
        );
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn what_waits_for_an_answer_keeps_its_place() {
    // From Vim: only the line that has the error ends, in a file of commands and in -c.
    let path = std::env::temp_dir().join(format!("vi-place-{}", std::process::id()));
    std::fs::write(&path, "1s/foo/bar/c|2,1d|3s/$/?/\n3s/$/!/\n").unwrap();
    let mut vi = edit(b"foo\nbar\nbaz", b"");
    press(&mut vi, format!(":so {}\ry", path.display()).as_bytes());
    std::fs::remove_file(path).unwrap();
    assert_eq!(vi.editor.buffer.bytes(), b"bar\nbar\nbaz!\n");
    let mut vi = edit(b"foo\nbar\nbaz", b"");
    let commands = ["1s/foo/bar/c|zzz|3s/$/?/", "2,1d", "3s/$/!/"];
    let commands = commands.map(|line| line.as_bytes().to_vec());
    vi.start(Vec::new(), commands.to_vec(), true);
    press(&mut vi, b"y");
    assert_eq!(vi.editor.buffer.bytes(), b"bar\nbar\nbaz!\n");
}

#[test]
fn an_empty_text_has_its_line_until_all_of_a_command_is_done() {
    // From Vim: the text, and whether it has a change.
    let path = std::env::temp_dir().join(format!("vi-empty-{}", std::process::id()));
    let write = format!(":g/^$/w {}\r", path.display());
    for (keys, text, changed) in [
        (":%s/$/x/c\ra", "x\n", true),
        (":%s/$/x\\rx/gc\ra", "x\nx\n", true),
        (":%s/$/x/c|%s/$/y/c\rna", "y\n", true),
        (":%s/$/x/c\rn", "", false),
        (":%s/$/x/c|2,1d\rq", "", false),
        (&write, "", false),
    ] {
        std::fs::write(&path, "").unwrap();
        let mut vi = edit(b"", b"");
        press(
            &mut vi,
            format!(":e! {}\r{keys}", path.display()).as_bytes(),
        );
        assert_eq!(vi.editor.buffer.bytes(), text.as_bytes(), "{keys:?}");
        assert_eq!(vi.editor.buffer.modified(), changed, "{keys:?}");
        assert_eq!(std::fs::read(&path).unwrap(), b"", "{keys:?}");
        std::fs::remove_file(&path).unwrap();
    }
}

pub(super) fn press(vi: &mut Visual, keys: &[u8]) {
    for &b in keys {
        let key = match b {
            8 => Key::Backspace,
            13 => Key::Enter,
            27 => Key::Escape,
            _ => Key::Byte(b),
        };
        vi.key(key, &mut io::sink());
        vi.frame(24, 40);
    }
}

#[test]
fn windows_outlive_a_terminal_that_is_too_small_for_them() {
    let mut vi = edit(b"one\ntwo\nthree", b"");
    vi.frame(24, 40);
    press(&mut vi, b":split\r:split\r:vsplit\r");
    for (rows, cols) in [(5, 40), (3, 2), (1, 1), (2, 40)] {
        vi.frame(rows, cols);
        for key in b"j\x17K\x17w\x17sk" {
            vi.key(Key::Byte(*key), &mut io::sink());
            vi.frame(rows, cols);
        }
    }
    vi.frame(24, 40);
    press(&mut vi, b":qa!\r");
    assert!(vi.editor.done());
}

#[test]
fn the_mouse_can_point_anywhere_in_any_mode() {
    let mut dice = Dice(7);
    for round in 0..150 {
        let mut vi = edit(b"one (two)\n\t\xe6\xbc\xa2 x\n\nfour", b":set mouse=a\r");
        let sizes = [(24, 80), (9, 20), (3, 7), (1, 1)];
        for _ in 0..60 {
            let keys = dice.pick(&[
                "i",
                "v",
                "V",
                "\x16",
                "d",
                "\x1b",
                ":",
                "x\r",
                "$",
                "G",
                ":sp\r",
                ":vs\r",
                ":tabnew\r",
                ":set nowrap\r",
                ":set wrap\r",
                "3",
                "y",
                "p",
                "\x17c",
                "u",
                "q:",
                ":set mousemodel=popup_setpos\r",
                ":set ch=3\r",
                "o",
                "\x0f",
            ]);
            press(&mut vi, keys.as_bytes());
            for _ in 0..3 {
                let bits = dice.pick(&[
                    "0", "1", "2", "32", "34", "64", "65", "66", "67", "8", "10", "16", "4",
                ]);
                let places = ["1", "2", "3", "7", "8", "9", "20", "24", "80", "65535"];
                let (col, row) = (dice.pick(&places), dice.pick(&places));
                let last = dice.pick(&["M", "M", "m"]);
                let report = format!("\x1b[<{bits};{col};{row}{last}");
                if let Some(key) = vi.mouse_key(report.as_bytes()) {
                    vi.key(key, &mut io::sink());
                }
                let (rows, cols) = sizes[round % 4];
                vi.frame(rows, cols);
            }
        }
    }
}

#[test]
fn a_long_line_can_get_shorter_in_another_window() {
    let mut vi = edit(&b"word ".repeat(900), b"");
    vi.frame(24, 40);
    press(&mut vi, b"$:split\r0D\x17w");
    assert_eq!(vi.editor.buffer.bytes(), b"\n");
    press(&mut vi, b"u$\x17w0Dix\x0e\x1b\x17w");
}

#[test]
fn a_window_that_closes_by_force_keeps_the_text() {
    let mut vi = edit(b"one", b"");
    vi.frame(24, 40);
    press(&mut vi, b"Akept\x1b:new\rAmore\x1b:close!\r:q\r");
    assert!(!vi.editor.done());
    press(&mut vi, b":hide b 2\r");
    assert_eq!(vi.editor.buffer.bytes(), b"more\n");
}

#[test]
fn a_command_for_each_file_waits_for_the_answers() {
    let mut vi = edit(b"old old", b":set hidden\r:e vi-no-file\riold\x1b");
    press(&mut vi, b":bufdo %s/old/new/gc\rnyy");
    assert_eq!(vi.editor.buffer.bytes(), b"new\n");
    press(&mut vi, b":b 1\r");
    assert_eq!(vi.editor.buffer.bytes(), b"old new\n");
}

struct Always(bu_lines::Answer);

impl bu_lines::Asks for Always {
    fn warn(&self, _: &[u8], _: &str, _: &[u8]) -> (Option<u8>, bool) {
        (None, false)
    }
    fn agree(&self, _: &[u8], _: &str) -> (bool, String) {
        (false, String::new())
    }
    fn ask(&self, _: &[u8], _: &bu_lines::Opener) -> bu_lines::Answer {
        self.0
    }
    fn choose(&self, _: &[u8], _: &str, _: &[u8]) -> Option<u8> {
        None
    }
}

/// Measured with Vim, for files a, b, c, and d that have their name on two lines, when other
/// editors have b and c open. Each row has the commands of -c, the keys, and what is in the
/// files after :wall when each answer is e, q, or a. An @ is the folder.
const ANSWERED: [(&[&str], &str, [&str; 3]); 14] = [
    // What a line, a mapping, and :normal still have to do.
    (
        &[],
        ":e @/b | s/^/X/ | s/$/Y/\r",
        [
            "a.a. XbY.b. c.c. d.d.",
            "a.a. b.b. c.c. d.d.",
            "a.a. b.b. c.c. d.d.",
        ],
    ),
    (
        &["map gz :e @/b<CR>IX<Esc>"],
        "gz",
        ["a.a. b.b. c.c. d.d."; 3],
    ),
    (
        &["map gz :e @/b<CR>:e @/c<CR>IX<Esc>", "map gq gzAY<Esc>"],
        "gq",
        ["a.a. b.b. c.c. d.d."; 3],
    ),
    (
        &["map gz :e @/b<CR>IX<Esc>", "map gq gz:e @/c<CR>AY<Esc>"],
        "gq",
        ["a.a. b.b. c.c. d.d."; 3],
    ),
    (
        &[],
        ":normal :e @/b\x16\rIX\x16\x1b\r",
        ["a.a. b.b. c.c. d.d."; 3],
    ),
    (
        &["map gz :e @/b<CR>IX<Esc>", "normal gzAY", "s/$/Z/"],
        "",
        [
            "a.a. bZ.b. c.c. d.d.",
            "aZ.a. b.b. c.c. d.d.",
            "a.a. b.b. c.c. d.d.",
        ],
    ),
    // Each window, argument, and file.
    (
        &["sp @/d"],
        ":windo e @/b | s/^/X/\r",
        [
            "a.a. XXb.b. c.c. d.d.",
            "a.a. b.b. c.c. d.d.",
            "a.a. b.b. c.c. d.d.",
        ],
    ),
    (
        &["args @/a @/b @/c @/d"],
        ":argdo s/^/X/\r",
        [
            "Xa.a. Xb.b. Xc.c. Xd.d.",
            "Xa.a. b.b. c.c. d.d.",
            "Xa.a. b.b. c.c. d.d.",
        ],
    ),
    (
        &["args @/a @/b @/c @/d"],
        ":bufdo s/^/X/\r",
        [
            "Xa.a. Xb.b. Xc.c. Xd.d.",
            "Xa.a. b.b. c.c. d.d.",
            "Xa.a. b.b. c.c. d.d.",
        ],
    ),
    // A script goes on after a command that fails, and one inside another too.
    (
        &[],
        ":so @/s | s/$/Z/\r",
        [
            "1a.a. 2b3Z.b. c.c. d.d.",
            "21a3Z.a. b.b. c.c. d.d.",
            "1a.a. b.b. c.c. d.d.",
        ],
    ),
    (
        &[],
        ":so @/t | s/$/Z/\r",
        [
            "1a.a. 2b34Z.b. c.c. d.d.",
            "21a34Z.a. b.b. c.c. d.d.",
            "1a.a. b.b. c.c. d.d.",
        ],
    ),
    (
        &["so @/s", "s/$/Z/"],
        "",
        [
            "1a.a. 2b3Z.b. c.c. d.d.",
            "21a3Z.a. b.b. c.c. d.d.",
            "1a.a. b.b. c.c. d.d.",
        ],
    ),
    (
        &["e @/b", "s/^/X/", "e @/c", "s/^/Y/"],
        "",
        [
            "a.a. Xb.b. Yc.c. d.d.",
            "YXa.a. b.b. c.c. d.d.",
            "a.a. b.b. c.c. d.d.",
        ],
    ),
    (
        &["e @/b | s/^/X/", "e @/c | s/^/Y/", "s/$/Z/"],
        "",
        [
            "a.a. Xb.b. YcZ.c. d.d.",
            "aZ.a. b.b. c.c. d.d.",
            "a.a. b.b. c.c. d.d.",
        ],
    ),
];

#[test]
fn a_folder_shows_what_is_in_it() {
    let root = std::env::temp_dir().join(format!("vi-folder-{}", std::process::id()));
    std::fs::create_dir_all(root.join("sub/deep")).unwrap();
    for (name, text) in [
        ("b file", "text\n"),
        ("a", "first\n"),
        ("sub/in", "inside\n"),
    ] {
        std::fs::write(root.join(name), text).unwrap();
    }
    let after = |keys: &[u8]| {
        let mut editor = Editor::new(Options {
            ex: true,
            ..Default::default()
        });
        editor.asker = Some(std::rc::Rc::new(Always(bu_lines::Answer::Edit)));
        let name = root.to_str().unwrap().as_bytes();
        editor.open(name, &mut io::sink()).unwrap();
        let mut vi = Visual::new(editor);
        vi.start(Vec::new(), Vec::new(), true);
        press(&mut vi, keys);
        let text = String::from_utf8(vi.editor.buffer.bytes()).unwrap();
        let text = text.lines().filter(|line| !line.starts_with('"'));
        (vi.pos.row, text.collect::<Vec<_>>().join(" "))
    };
    let list = "../ sub/ a b file";
    assert_eq!(after(b""), (3, list.into()));
    assert_eq!(after(b"ddix\x1b:s/a/b/\r"), (3, list.into()));
    assert_eq!(after(b"G\r"), (1, "text".into()));
    assert_eq!(after(b"j\r"), (3, "../ deep/ in".into()));
    // Up again, the cursor is on the folder that was left.
    assert_eq!(after(b"j\rG-"), (4, list.into()));
    assert_eq!(after(b"j\r\r"), (4, list.into()));
    // Neither goes for a text, and a file leads to its folder.
    assert_eq!(after(b"/^a\r\rox\x1b-:set hidden\r:Ex\r"), (3, list.into()));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_list_stays_with_its_folder_and_opens_only_files() {
    let root = std::env::temp_dir().join(format!("vi-list-{}", std::process::id()));
    for (folder, text) in [("a", "right\n"), ("b", "wrong\n")] {
        std::fs::create_dir_all(root.join(folder)).unwrap();
        std::fs::write(root.join(folder).join("report"), text).unwrap();
    }
    std::os::unix::net::UnixListener::bind(root.join("a/socket")).unwrap();
    std::os::unix::fs::symlink("/dev/zero", root.join("a/endless")).unwrap();
    let mut editor = Editor::new(Options {
        ex: true,
        ..Default::default()
    });
    editor.asker = Some(std::rc::Rc::new(Always(bu_lines::Answer::Edit)));
    let name = root.join("a");
    let name = name.to_str().unwrap();
    editor.open(name.as_bytes(), &mut io::sink()).unwrap();
    let mut vi = Visual::new(editor);
    vi.start(Vec::new(), Vec::new(), true);
    let mut after = |keys: &str| {
        press(&mut vi, keys.as_bytes());
        let text = String::from_utf8(vi.editor.buffer.bytes()).unwrap();
        (text, String::from_utf8(vi.message.clone()).unwrap())
    };
    // The list is of a, by the name that a has in a. Other tests have names in this folder too.
    let _turn = super::random::took_turn();
    after(&format!(":cd {name}\r:e .\r:cd ../b\r"));
    let list = after("").0;
    for name in ["socket", "endless"] {
        let (text, said) = after(&format!("/^{name}\r\r"));
        assert_eq!(
            (text, said),
            (list.clone(), format!("\"{name}\" is not a file"))
        );
    }
    assert_eq!(after("/^report\r\r").0, "right\n");
    assert_eq!(after(":e #\r").0, list);
    // Also where the list went away before another folder became the current one.
    after(&format!(":cd {name}\r:bw!\r:e .\r/^report\r\r:cd ../b\r"));
    assert_eq!(after(":e #\r").0, list);
    assert_eq!(after("/^report\r\r").0, "right\n");
    // Also where a command goes to another folder before the file is read.
    after(&format!(
        ":cd {name}\r:bw!\r:e .\r:au BufReadPre * cd ../b\r"
    ));
    assert_eq!(after("/^report\r\r").0, "right\n");
    after(":au! BufReadPre\r");
    // As the original does it, the text of a device is empty.
    let (text, said) = after(":e /dev/zero\r");
    assert_eq!((&text[..], &said[..]), ("", "\"/dev/zero\" is not a file"));
    std::env::set_current_dir("/").unwrap();
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn what_opens_a_file_goes_on_with_the_answer() {
    use bu_lines::Answer::{Abort, Edit, Quit};
    use std::{fs, os::unix::ffi::OsStrExt, rc::Rc};
    let root = std::env::temp_dir().join(format!("vi-answers-{}", std::process::id()));
    let root = root.to_str().unwrap();
    let open = |name: &str, answer: bu_lines::Answer| {
        let mut editor = Editor::new(Options {
            ex: true,
            ..Default::default()
        });
        editor.asker = Some(Rc::new(Always(answer)));
        editor.ask = true;
        for line in ["set hidden", &format!("set directory={root}/held")] {
            let nothing = (&mut io::empty(), &mut io::sink());
            editor
                .command(line.as_bytes(), nothing.0, nothing.1)
                .unwrap();
        }
        editor
            .open(format!("{root}/{name}").as_bytes(), &mut io::sink())
            .unwrap();
        editor
    };
    for (commands, keys, wanted) in ANSWERED {
        for (answer, wanted) in [Edit, Quit, Abort].into_iter().zip(wanted) {
            fs::create_dir_all(format!("{root}/held")).unwrap();
            for name in ["a", "b", "c", "d"] {
                fs::write(format!("{root}/{name}"), format!("{name}\n{name}\n")).unwrap();
            }
            let script = format!("s/^/1/\ne {root}/b\ns/^/2/\nnosuch\ns/$/3/\n");
            fs::write(format!("{root}/s"), script).unwrap();
            fs::write(format!("{root}/t"), format!("so {root}/s\ns/$/4/\n")).unwrap();
            let _others = ["b", "c"].map(|name| open(name, Edit));
            // They are other processes, by the names of the files that they keep locked.
            for entry in fs::read_dir(format!("{root}/held")).unwrap() {
                let path = entry.unwrap().path();
                let name =
                    String::from_utf8_lossy(path.file_name().unwrap().as_bytes()).into_owned();
                let (kept, _) = name.rsplit_once('-').unwrap();
                fs::rename(&path, path.with_file_name(format!("{kept}-1"))).unwrap();
            }
            let mut vi = Visual::new(open("a", answer));
            let commands = commands
                .iter()
                .map(|line| line.replace('@', root).into_bytes());
            vi.start(Vec::new(), commands.collect(), true);
            press(&mut vi, keys.replace('@', root).as_bytes());
            vi.key(Key::Escape, &mut io::sink());
            press(&mut vi, b":wall\r");
            let texts =
                ["a", "b", "c", "d"].map(|name| fs::read(format!("{root}/{name}")).unwrap());
            let texts = String::from_utf8(texts.join(&b" "[..]))
                .unwrap()
                .replace('\n', ".");
            assert_eq!(texts, wanted, "{keys:?} {answer:?}");
            drop((vi, _others));
            fs::remove_dir_all(root).unwrap();
        }
    }
}

#[test]
fn a_command_for_one_file_ends_with_its_last_answer() {
    // Two tests cannot save in one folder at once.
    let folder = std::env::temp_dir().join(format!("vi-one-{}", std::process::id()));
    std::fs::create_dir(&folder).unwrap();
    let save = format!(":w {}/doc\r", folder.display());
    let mut vi = edit(b"old old", save.as_bytes());
    std::fs::remove_dir_all(folder).unwrap();
    press(&mut vi, b":bufdo %s/old/new/gc\ryy");
    assert_eq!(vi.editor.buffer.bytes(), b"new new\n");
    // It has no turn left, and so nothing to say of the text that is not saved.
    assert_eq!(vi.message, b"");
}

#[test]
fn names_that_all_fit_share_whole_characters() {
    let ending = |text: &str| bu_lines::Ending {
        text: text.into(),
        name: text.into(),
    };
    let common = |texts: [&str; 2]| crate::prompt::common(&texts.map(ending));
    assert_eq!(common(["caf\u{e9}s", "caf\u{e8}s"]), b"caf");
    assert_eq!(common(["\u{e9}a", "\u{e9}b"]), "\u{e9}".as_bytes());
    assert_eq!(common(["a\\;b", "a\\&c"]), b"a");
}

#[test]
fn a_very_long_word_is_completed_at_once() {
    let mut vi = edit(&b"f".repeat(1 << 20), b"");
    vi.frame(24, 80);
    let start = std::time::Instant::now();
    press(&mut vi, b"oword\x1boa\x0e\x1b");
    press(&mut vi, b"of\x0e\x1b");
    assert_eq!(vi.editor.buffer.line(4).map(<[u8]>::len), Some(1 << 20));
    assert!(start.elapsed().as_secs() < 20);
}

// The table's fields, as tests/keys.py quotes them.
fn unquote(field: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut bytes = field.bytes();
    while let Some(b) = bytes.next() {
        let quoted = (b == b'\\').then(|| bytes.next()).flatten();
        out.push(match quoted {
            None => b,
            Some(b'n') => b'\n',
            Some(b't') => b'\t',
            Some(b'r') => b'\r',
            Some(b'e') => 27,
            Some(b'x') => {
                let digits = [bytes.next().unwrap(), bytes.next().unwrap()];
                u8::from_str_radix(std::str::from_utf8(&digits).unwrap(), 16).unwrap()
            }
            Some(c) => c,
        });
    }
    out
}

/// Every row of tests/keys.tsv, which tests/keys.py records from Vim.
#[test]
fn keys_match_vim() {
    let path = std::env::var("VI_KEYS")
        .unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/tests/keys.tsv").into());
    let table = std::fs::read_to_string(path).unwrap();
    let doc = std::env::temp_dir().join(format!("vi-keys-{}", std::process::id()));
    let mut texts = std::collections::BTreeMap::new();
    let mut failed = 0;
    let mut total = 0;
    for row in table.lines() {
        let fields: Vec<_> = row.split('\t').collect();
        if let ["=", name, text] = fields[..] {
            texts.insert(name, unquote(text));
            continue;
        }
        let [name, line, col, options, keys, after, to_line, to_col, register] = fields[..] else {
            panic!("bad row {row}");
        };
        total += 1;
        std::fs::write(&doc, &texts[name]).unwrap();
        let mut ed = Editor::new(Options {
            ex: true,
            ..Default::default()
        });
        ed.open(doc.as_os_str().as_bytes(), &mut io::sink())
            .unwrap();
        ed.buffer.focus(line.parse().unwrap());
        let mut vi = Visual::new(ed);
        if !options.is_empty() {
            vi.editor
                .command(
                    format!("set {options}").as_bytes(),
                    &mut io::empty(),
                    &mut io::sink(),
                )
                .unwrap();
        }
        vi.frame(24, 80);
        vi.pos = crate::motion::Pos::new(line.parse().unwrap(), col.parse::<usize>().unwrap() - 1);
        for b in unquote(keys) {
            let key = match b {
                27 => Key::Escape,
                13 => Key::Enter,
                8 => Key::Backspace,
                _ => Key::Byte(b),
            };
            vi.key(key, &mut Vec::new());
            vi.frame(24, 80);
        }
        let mut stored = Vec::new();
        if let Some((lines, shape)) = vi.editor.buffer.register(b'"') {
            stored = lines.join(&b'\n');
            if shape == bu_lines::RegisterShape::Lines {
                stored.push(b'\n');
            }
        }
        let at = vi.clamp(vi.pos, false);
        let at = (at.row.to_string(), (at.col + 1).to_string());
        let bytes = vi.editor.buffer.bytes();
        let mut wanted = match after {
            "=" => texts[name].clone(),
            _ => unquote(after),
        };
        if !wanted.ends_with(b"\n") && after == "=" {
            wanted.push(b'\n');
        }
        let same = bytes == wanted
            && (at.0.as_str(), at.1.as_str()) == (to_line, to_col)
            && stored == unquote(register);
        if !same {
            failed += 1;
            println!(
                "{row}\n\tgot\t{}\t{},{}\t[{}]\t{}",
                bytes.escape_ascii(),
                at.0,
                at.1,
                stored.escape_ascii(),
                vi.message.escape_ascii()
            );
        }
    }
    let _ = std::fs::remove_file(doc);
    assert_eq!(failed, 0, "of {total} rows");
}

/// Every case of tests/screens.tsv, which tests/screens.py records from Vim.
#[test]
fn screens_match_vim() {
    let table = include_str!("../tests/screens.tsv");
    let folder = std::env::temp_dir().join(format!("vi-screens-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    // The names on the status lines are relative. Only the random tests have such names too.
    let _turn = super::random::took_turn();
    std::env::set_current_dir(&folder).unwrap();
    let (files, cases) = table.split_once("\n= ").unwrap();
    for file in files.lines() {
        let [_, name, text] = file.split('\t').collect::<Vec<_>>()[..] else {
            panic!("bad file {file}");
        };
        std::fs::write(name, unquote(text)).unwrap();
    }
    let mut failed = 0;
    for case in cases.split("\n= ") {
        let mut lines = case.lines();
        let head = lines.next().unwrap();
        let mut fields = head.split('\t');
        let mut ed = Editor::new(Options {
            ex: true,
            ..Default::default()
        });
        ed.open(fields.next().unwrap().as_bytes(), &mut io::sink())
            .unwrap();
        ed.buffer.focus(1);
        let options = format!("set so=0 display= {}", fields.next().unwrap());
        ed.command(options.as_bytes(), &mut io::empty(), &mut io::sink())
            .unwrap();
        let mut vi = Visual::new(ed);
        let look = |vi: &mut Visual| {
            let (mut rows, row, col) = vi.frame(16, 44);
            rows.pop();
            let plain = |row: Vec<u8>| {
                let text = String::from_utf8(row).unwrap();
                let mut parts = text.split("\x1b[");
                let mut out = parts.next().unwrap().to_owned();
                for part in parts {
                    out += part.split_once('m').unwrap().1;
                }
                format!("|{}", out.trim_end())
            };
            let mut rows: Vec<_> = rows.into_iter().map(plain).collect();
            rows.push(format!("@{row},{col}"));
            rows
        };
        look(&mut vi);
        for step in fields {
            for b in unquote(step) {
                let key = match b {
                    27 => Key::Escape,
                    13 => Key::Enter,
                    127 => Key::Backspace,
                    _ => Key::Byte(b),
                };
                vi.key(key, &mut Vec::new());
            }
            look(&mut vi);
        }
        let (got, wanted) = (look(&mut vi), lines.collect::<Vec<_>>());
        if got != wanted {
            failed += 1;
            println!("= {head}");
            for (got, wanted) in got.iter().zip(&wanted) {
                let mark = if got == wanted { ' ' } else { '!' };
                println!("{mark} {got:46} {wanted}");
            }
        }
    }
    std::env::set_current_dir("/").unwrap();
    std::fs::remove_dir_all(folder).unwrap();
    assert_eq!(failed, 0);
}

/// Measured: every way to an operator, and what the terminal pastes, leave the text alone.
#[test]
fn nothing_changes_text_that_is_not_modifiable() {
    for keys in [
        "dfc", "dtc", "d;", "dw", "d/c\r", "d`a", "d'a", "diw", "dvfc", "Vgw", "viwd", "gww",
        "gUfc", "rx", "x", "p", "J", ".",
    ] {
        let mut vi = edit(b"abc def\nx", b"xux");
        vi.editor.buffer.mark(b'a', 2, 0).unwrap();
        press(&mut vi, b"ufc0:set noma\r");
        press(&mut vi, keys.as_bytes());
        assert_eq!(vi.editor.buffer.bytes(), b"abc def\nx\n", "{keys}");
    }
    let mut vi = edit(b"abc", b":set noma\r");
    vi.key(Key::Paste(b"x".to_vec()), &mut Vec::new());
    assert_eq!(vi.editor.buffer.bytes(), b"abc\n");
    press(&mut vi, b"yfc:set ma\rP");
    assert_eq!(vi.editor.buffer.bytes(), b"abcabc\n");
    // The option can change in the middle of an insertion.
    for keys in [
        "\x12\"",
        "\x12\x12\"",
        "x",
        "\x08",
        "\x17",
        "\x14",
        "\r",
        "\x16x",
        "\x0be:",
        "\x0e",
    ] {
        let mut vi = edit(b"abc", b"yfcA\x0f:set noma\r");
        press(&mut vi, keys.as_bytes());
        vi.key(Key::Paste(b"x".to_vec()), &mut Vec::new());
        press(&mut vi, b"\x1b");
        assert_eq!(vi.editor.buffer.bytes(), b"abc\n", "{keys:?}");
    }
}

/// Measured in Vim, key by key: Enter passes over a match at the very start of the text that
/// Ctrl-G or Ctrl-T came to, and stays at any other.
#[test]
fn enter_takes_the_match_that_ctrl_g_came_to() {
    for (keys, row, col) in [
        ("/o\x07\r", 2, 1),
        ("/o\x07\x07\r", 3, 6),
        ("/o\x07\x07\x07\r", 1, 6),
        ("/o\x07\x07\x07\x07\r", 1, 6),
        ("/o\x14\r", 1, 6),
        ("/o\x14\x14\r", 3, 6),
        ("j?o\x14\r", 1, 0),
    ] {
        let vi = edit(
            b"one two\nfour\nseven o",
            [b":set is\r", keys.as_bytes()].concat().as_slice(),
        );
        assert_eq!((vi.pos.row, vi.pos.col), (row, col), "{keys:?}");
    }
}

/// Measured: an arrow after Ctrl-G U leaves the cursor at text that gR did not write.
#[test]
fn backspace_over_cells_takes_whole_characters() {
    for (keys, wanted) in [
        ("x\x07U>\x08", "x\u{65e5}\u{672c}\n"),
        ("\u{e9}\x07U>\x07U>\x08", "\u{e9} \u{65e5}\n"),
    ] {
        let mut vi = edit("\u{65e5}\u{672c}".as_bytes(), b"gR");
        for &b in keys.as_bytes() {
            let key = match b {
                b'>' => Key::Right,
                8 => Key::Backspace,
                _ => Key::Byte(b),
            };
            vi.key(key, &mut Vec::new());
        }
        let bytes = vi.editor.buffer.bytes();
        assert_eq!(String::from_utf8(bytes).as_deref(), Ok(wanted), "{keys}");
    }
}

/// The name of a stranger's file must not reach the terminal as it is.
#[test]
fn the_ruler_shows_a_name_without_its_control_characters() {
    let mut vi = edit(b"abc\n", b"");
    let set = |vi: &mut crate::Visual, line: &str| {
        let line = line.as_bytes();
        vi.editor
            .command(line, &mut io::empty(), &mut io::sink())
            .unwrap();
    };
    set(&mut vi, "file /a\x1b]2;b\x07");
    set(&mut vi, "set ruler ruf=%30(%F%)");
    let (rows, ..) = vi.frame(24, 80);
    let last = rows.last().unwrap();
    assert!(last.ends_with(b"/a^[]2;b^G"), "{}", last.escape_ascii());
}

/// The commands of Ex mode start at the cursor's line.
#[test]
fn ex_mode_goes_on_at_the_cursor() {
    for keys in [&b"jQ"[..], b"jgQ"] {
        let vi = edit(b"a\nb\nc\n", keys);
        assert!(vi.line_mode);
        assert_eq!(vi.editor.buffer.current(), 2);
    }
}

/// Measured in Vim: a command that does not exist is an error before a range that does not.
#[test]
fn a_line_is_checked_for_its_command_first() {
    for (keys, wanted) in [
        (":10 pears\r", "E492: Not an editor command: 10 pears"),
        (":2,1pears\r", "E492: Not an editor command: 2,1pears"),
        (":'xpears\r", "E20: Mark not set"),
        (":10print\r", "E16: Invalid range"),
    ] {
        let vi = edit(b"a\nb\n", keys.as_bytes());
        let message = String::from_utf8_lossy(&vi.message);
        assert_eq!(message, wanted, "{keys:?}");
    }
}

/// Measured in Vim: with the offset e it is the end of a match that is before or after the cursor.
#[test]
fn a_search_for_an_end_says_when_it_went_around() {
    for (keys, wanted) in [
        ("$?wren\r//e\r", "/wren/e"),
        ("/wren/e\rn", "search hit BOTTOM, continuing at TOP"),
    ] {
        let vi = edit(b"a wren\nb wren here", format!("G{keys}").as_bytes());
        let message = String::from_utf8_lossy(&vi.message);
        assert!(message.starts_with(wanted), "{keys:?}: {message}");
    }
}

/// Measured in Vim: numbers in a block leave the cursor at its left column.
#[test]
fn a_block_of_numbers_ends_at_its_corner() {
    let vi = edit(b"a = 1\nb = 2\nc = 3", b"0ww\x16jjhhh\x01");
    assert_eq!(vi.editor.buffer.bytes(), b"a = 2\nb = 3\nc = 4\n");
    assert_eq!((vi.pos.row, vi.pos.col), (1, 1));
}

/// Measured in Vim: the slash ends the comment only right after the marks.
#[test]
fn a_slash_in_another_line_is_no_end_of_a_comment() {
    let start = b":set fo+=o com=s1:/*,mb:*,ex:*/\ro";
    for (keys, line) in [
        (&[][..], " */"),
        (&[Key::Down, Key::Down, Key::End], "  alpha beta/"),
    ] {
        let mut vi = edit(b"/* note\n\n  alpha beta", start);
        for key in keys {
            vi.key(key.clone(), &mut io::sink());
        }
        vi.key(Key::Byte(b'/'), &mut io::sink());
        let row = vi.pos.row;
        assert_eq!(vi.editor.buffer.line(row), Some(line.as_bytes()));
    }
}

/// What = makes of a text of some type, and what keys make of a new one.
pub(crate) fn reindented(kind: &str, text: &str) -> String {
    let keys = format!(":set sw=4 et inde={kind}\rgg=G");
    let text = edit(text.trim_end().as_bytes(), keys.as_bytes());
    String::from_utf8(text.editor.buffer.bytes()).unwrap()
}

#[test]
fn a_new_indent_keeps_what_a_text_of_the_shell_or_of_php_says() {
    let text =
        "if a; then\ncat << EOF\none\n  EOF\nEOF\ncat <<-'B C'; cat<<\\D\n\tb {\n\tB C\n   \nD\n\
                echo $((1 << b)) $(( (1) << c ))\nd <<< e\nf\nfi\n";
    let want = "if a; then\n    cat << EOF\none\n  EOF\nEOF\n    cat <<-'B C'; cat<<\\D\n\tb {\n\tB C\n   \nD\n    \
                echo $((1 << b)) $(( (1) << c ))\n    d <<< e\n    f\nfi\n";
    assert_eq!(reindented("sh", text), want);
    let text = "if (a) {\nb(<<<EOT\n one {\n  EOT, 1);\nc(1 << d);\n}\n";
    let want = "if (a) {\n    b(<<<EOT\n one {\n  EOT, 1);\n    c(1 << d);\n}\n";
    assert_eq!(reindented("php", text), want);
}

/// In YAML and Python the indents are what the text says.
#[test]
fn a_new_indent_leaves_each_line_in_its_block() {
    for text in ["password:\nport: 5432\n", "a:\n- b:\n  c: 'd'\n- e\nf:\n"] {
        assert_eq!(reindented("yaml", text), text);
    }
    let text = "a:\n  b:\n  c: |\n    if d: e\n      f: g\n\n  h: [i,\n    j]\n  # k\n  l: \"m\n    n: o\"\n  p:\n  \
                - |\n    \tq: r\n  -\n    s: 't\\'\n    u: v [\n  w: x\ny:\n";
    let want = "a:\n    b:\n    c: |\n      if d: e\n        f: g\n\n    h: [i,\n      j]\n    # k\n    l: \"m\n      n: o\"\n    \
                p:\n    - |\n      \tq: r\n    -\n        s: 't\\'\n        u: v [\n    w: x\ny:\n";
    assert_eq!(reindented("yaml", text), want);
    let text =
        "for a in b:\n        if c:\n                d\n        e\n        return\n        f\ng\n";
    let want = "for a in b:\n    if c:\n        d\n    e\n    return\n    f\ng\n";
    assert_eq!(reindented("python", text), want);
}

/// Each of these has the indents that it should have, and gets them back.
#[test]
fn a_text_without_indents_gets_those_of_its_blocks() {
    let texts = [
        (
            "sql",
            "begin\n    if a then b; end if;\n    while c loop\n        case d\n        when 1 then\n            e;\n        \
             else\n            f;\n        end case;\n    end loop;\nexception\n    when g then\n        h;\nend;\n\
             begin;\nselect case when i then j else k end;\ncommit;\n",
        ),
        (
            "awk",
            "function f(a,\n           b) {\n    if (a) {\n        c\n    } else if (b)\n        d\n    else {\n        \
             return a &&\n               b\n    }\n    switch (c) {\n        case /x{/:\n            d / 2\n    }\n}\n\
             /a/ { e }\n",
        ),
        (
            "terraform",
            "a \"b\" {\n    c = { for k, v in d :\n        k => v # {\n    }\n    e = f(\n        g,\n        {\n            \
             h = 1\n        }\n    )\n}\n",
        ),
        (
            "cmake",
            "IF(a)\n    Set(b [[ ( ]] \"(\"\n        if)\nELSE()\n    c() # (\nENDIF()\nset(else d)\n",
        ),
    ];
    for (kind, text) in texts {
        let flat: Vec<&str> = text.lines().map(str::trim_start).collect();
        assert_eq!(reindented(kind, &flat.join("\n")), text, "{kind}");
    }
    // The lines of a text that ends with a word are not the language's own.
    let text = "a {\nb = <<-C\n  d {\n  C\ne = 1\n}\n";
    let want = "a {\n    b = <<-C\n  d {\n  C\n    e = 1\n}\n";
    assert_eq!(reindented("terraform", text), want);
}

#[test]
fn paste_turns_the_indents_of_a_type_off() {
    let keys = b":set sw=4 et inde=python paste\riif a:\r    b\rc\x1bod\x1b";
    let text = edit(b"", keys).editor.buffer.bytes();
    assert_eq!(text, b"if a:\n    b\nc\nd\n");
}

#[test]
fn a_very_long_line_gets_its_indent_at_once() {
    let start = std::time::Instant::now();
    let text = format!("[{}]", "{\"a\": [1]},".repeat(200_000));
    assert_eq!(reindented("json", &text).len(), text.len() + 1);
    let text = "<pre a=\"b\">c</pre>".repeat(100_000);
    assert_eq!(reindented("html", &text).len(), text.len() + 1);
    assert!(start.elapsed().as_secs() < 20);
}

#[test]
fn a_window_without_room_leads_to_no_event() {
    let mut vi = edit(b"one", b"");
    vi.frame(24, 40);
    press(&mut vi, b":set noea\r:au WinLeave,WinEnter * normal Ax\r");
    press(&mut vi, b":sp\r");
    assert_eq!(vi.editor.buffer.bytes(), b"onexx\n");
    vi.frame(5, 40);
    press(&mut vi, b":res 1\r");
    let before = (vi.windows.count(), vi.editor.buffer.bytes());
    press(&mut vi, b":sp\r\x17v\x17s");
    let after = (vi.windows.count(), vi.editor.buffer.bytes());
    assert_eq!(before.0 + 1, after.0);
    assert_eq!(after.1, b"onexxxx\n");
}

#[test]
fn a_window_that_closes_keeps_the_text_that_an_event_leads_to() {
    let mut vi = edit(b"one", b"");
    vi.frame(24, 40);
    press(
        &mut vi,
        b":new\r:new\riunsaved\x1b:hide\r:au BufLeave * b 3\r:close!\r",
    );
    assert_eq!(vi.windows.count(), 1);
    assert!(vi.editor.is_unsaved(3));
}

/// Small texts that are the same in each run.
struct Dice(u64);

impl Dice {
    fn below(&mut self, most: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) as usize % most
    }
    fn pick<T: Copy>(&mut self, all: &[T]) -> T {
        all[self.below(all.len())]
    }
}

/// What the blanks in front of a line have to say. A place is a line, and how far into its text.
#[derive(Clone, Copy)]
enum Says {
    Nothing,
    Same(usize, usize),
    Under(usize, usize),
    /// A line of a block whose first text is in some line, with this many blanks of its own.
    Text(usize, usize),
}

/// A YAML text with what it says.
struct Yaml {
    dice: Dice,
    lines: Vec<String>,
    says: Vec<Vec<Says>>,
}

impl Yaml {
    fn line(&mut self, col: usize, text: &str, says: &[Says]) -> usize {
        self.lines.push(" ".repeat(col) + text);
        self.says.push(says.to_vec());
        self.lines.len() - 1
    }

    /// Keys in some column, whose first can be behind a dash.
    fn map(&mut self, col: usize, parent: Option<(usize, usize)>, mut dash: bool, deep: usize) {
        let mut first = None;
        for _ in 0..1 + self.dice.below(3) {
            if !dash && self.dice.below(8) == 0 {
                let at = self.dice.below(9);
                self.line(at, "# a: \"b", &[Says::Nothing]);
            }
            let says = match (first, parent) {
                (Some((row, at)), _) => Says::Same(row, at),
                (None, Some((row, at))) => Says::Under(row, at),
                _ => Says::Nothing,
            };
            let key = self.dice.pick(&["a", "\"b #\"", "'c: d'", "&e f", "g#h"]);
            let row = self.lines.len();
            let at = if dash { 2 } else { 0 };
            self.value(col, key, (row, at), deep);
            if dash {
                self.lines[row].replace_range(col - 2..col, "- ");
            } else {
                self.says[row].push(says);
            }
            first.get_or_insert((row, at));
            dash = false;
        }
    }

    fn value(&mut self, col: usize, key: &str, place: (usize, usize), deep: usize) {
        let under = Says::Under(place.0, place.1);
        let kind = if deep == 0 {
            self.dice.below(6)
        } else {
            self.dice.below(12)
        };
        match kind {
            0..=2 => {
                let value = self.dice.pick(&[
                    "\"issue #1\"",
                    "'it''s # \"x'",
                    "\"a\\\" # b\" # \"c",
                    "d #\"e",
                    "f|",
                    "[g, \"]#\", {h: 'i]'}] # [",
                    "don't # it's",
                    "http://j#k",
                    "|-",
                ]);
                self.line(col, &format!("{key}: {value}"), &[]);
            }
            3 => {
                // A text whose blanks count.
                let mark = self.dice.pick(&["|", ">-", "|+ # \"l", "!!str |", "|2"]);
                self.line(col, &format!("{key}: {mark}"), &[]);
                let own = col
                    + if mark == "|2" {
                        2
                    } else {
                        1 + self.dice.below(5)
                    };
                let first = self.lines.len();
                let text = self.dice.pick(&["m: \"n", "- o", "# p", "\tq"]);
                self.line(own, text, &[under]);
                if mark == "|2" {
                    self.says[first].push(Says::Same(place.0, place.1 + 2));
                }
                for _ in 0..self.dice.below(4) {
                    let more = self.dice.below(4);
                    let text = self.dice.pick(&["", "r: 's", "}", "", "# t"]);
                    self.line(own + more, text, &[Says::Text(first, more)]);
                }
            }
            4 => {
                let (start, middle, end) = self.dice.pick(&[
                    ("\"u # v", "w: x", "\\\" y\" # z"),
                    ("'a", "- b: |", "# c'"),
                    ("[d, # ]", "\"e ]\", # \"", "f: 'g']"),
                    ("{", "h: \"}\",", "}"),
                ]);
                self.line(col, &format!("{key}: {start}"), &[]);
                for text in [middle, end] {
                    let more = 1 + self.dice.below(6);
                    self.line(col + more, text, &[under]);
                }
            }
            5 => {
                self.line(col, &format!("{key}:"), &[]);
            }
            6..=8 => {
                self.line(col, &format!("{key}: # i"), &[]);
                let more = 1 + self.dice.below(6);
                self.map(col + more, Some(place), false, deep - 1);
            }
            _ => {
                self.line(col, &format!("{key}:"), &[]);
                let more = self.dice.below(5);
                let mut first = None;
                for _ in 0..1 + self.dice.below(3) {
                    let row = self.lines.len();
                    let says = match first {
                        Some(first) => Says::Same(first, 0),
                        None if more == 0 => Says::Same(place.0, place.1),
                        None => under,
                    };
                    first.get_or_insert(row);
                    if self.dice.below(2) == 0 {
                        self.map(col + more + 2, None, true, deep - 1);
                        self.says[row].push(says);
                    } else {
                        self.line(col + more, "- \"j # k\"", &[says]);
                    }
                }
            }
        }
    }

    /// Whether the text still says the same with other blanks in front of its lines.
    fn is_said_by(&self, text: &str) -> bool {
        let lines: Vec<_> = text.lines().collect();
        let blanks = |row: usize| lines[row].len() - lines[row].trim_start_matches(' ').len();
        let same = |(row, line): (usize, &&str)| line.trim_start() == self.lines[row].trim_start();
        let says = |row: usize, says: &Says| match *says {
            Says::Nothing => true,
            Says::Same(other, at) => blanks(row) == blanks(other) + at,
            Says::Under(other, at) => blanks(row) > blanks(other) + at,
            Says::Text(first, 0) if lines[row].is_empty() => blanks(first) > 0,
            Says::Text(first, more) => {
                let empty = more == 0 && lines[row].trim().is_empty();
                let own = blanks(first) + more;
                blanks(row) == own || empty && blanks(row) < own
            }
        };
        lines.len() == self.lines.len()
            && lines.iter().enumerate().all(same)
            && (0..lines.len()).all(|row| self.says[row].iter().all(|what| says(row, what)))
    }
}

#[test]
fn a_new_indent_never_changes_what_a_yaml_text_says() {
    let (mut dice, mut moved) = (Dice(621), 0);
    for _ in 0..3000 {
        let mut yaml = Yaml {
            dice: Dice(dice.0),
            lines: Vec::new(),
            says: Vec::new(),
        };
        yaml.map(0, None, false, 3);
        let text = yaml.lines.join("\n") + "\nend: 1";
        yaml.line(0, "end: 1", &[Says::Same(0, 0)]);
        yaml.says[0] = Vec::new();
        yaml.says.last_mut().unwrap().clear();
        assert!(yaml.is_said_by(&text), "wrong text:\n{text}");
        dice.0 = yaml.dice.0;
        let width = 2 + dice.below(4);
        let rows = yaml.lines.len();
        let (from, to) = match dice.below(3) {
            0 => (1 + dice.below(rows), 1 + dice.below(rows)),
            _ => (1, rows),
        };
        let keys = format!(":set sw={width} et inde=yaml\r{from}G={to}G");
        let new = edit(text.as_bytes(), keys.as_bytes()).editor.buffer.bytes();
        let new = String::from_utf8(new).unwrap();
        assert!(
            yaml.is_said_by(&new),
            "sw={width} {from},{to}\n{text}\n\nis now\n\n{new}"
        );
        moved += usize::from(new.trim_end() != text);
    }
    assert!(moved > 1500, "{moved}");
}

/// Statements of a shell, and the same with the indents that they get.
struct Script {
    dice: Dice,
    text: String,
    want: String,
}

impl Script {
    fn line(&mut self, deep: usize, text: &str) {
        let blanks = self.dice.pick(&["", " ", "\t", "      "]);
        self.text += &format!("{blanks}{text}\n");
        self.want += &format!("{}{text}\n", "    ".repeat(deep));
    }
    /// A line that stays as it is.
    fn keep(&mut self, text: &str) {
        for all in [&mut self.text, &mut self.want] {
            *all += text;
            *all += "\n";
        }
    }

    fn statements(&mut self, deep: usize) {
        for _ in 0..1 + self.dice.below(4) {
            match self.dice.below(if deep < 4 { 10 } else { 8 }) {
                0..=2 => {
                    let text = self.dice.pick(&[
                        "echo $((1 << b)) $(( (1) << c ))",
                        "(( x = 1 << b ))",
                        "let x=1<<b",
                        "echo '<<EOF' \"<<EOF\" \\\" <<< EOF",
                        "# it's cat <<EOF",
                        "echo a # \"b <<EOF",
                        "echo '\\'",
                        "echo $'\\'' \"\\\"\"",
                        "x=${y#z} a[1]=c",
                    ]);
                    self.line(deep, text);
                }
                3..=7 => self.here(deep),
                8 => {
                    self.line(deep, "if a; then");
                    self.statements(deep + 1);
                    self.line(deep, "fi");
                }
                _ => {
                    self.line(deep, "for a in b; do");
                    self.statements(deep + 1);
                    self.line(deep, "done");
                }
            }
        }
    }

    fn here(&mut self, deep: usize) {
        let (command, ends, last) = self.dice.pick(&[
            ("cat <<EOF", &["EOF"][..], ""),
            ("let n+=1; cat <<EOF", &["EOF"], ""),
            ("let n+=1 && cat << 'E F' | wc", &["E F"], ""),
            ("tr a '\\' <<\\EOF", &["EOF"], ""),
            ("echo \"a # b\" 'c # d'; cat <<-\"EOF\"", &["\tEOF"], ""),
            ("cat <<A <<B", &["A", "B"], ""),
            ("a[1]=b; echo $((1<<2)); cat <<1", &["1"], ""),
            ("x=\"$(cat <<EOF", &["EOF"], ")\""),
            ("x=\"$(cat <<\"EOF\"", &["EOF"], ")\""),
            ("x=$(let y=1; cat <<EOF; echo \"$(b)\")", &["EOF"], ""),
            ("(( x <<= 1 )); let y=1<<2; cat <<'EOF'", &["EOF"], ""),
        ]);
        self.line(deep, command);
        for end in ends {
            for _ in 0..self.dice.below(5) {
                let body = self.dice.pick(&[
                    "if a; then",
                    "fi",
                    "",
                    "   ",
                    "\tb",
                    "it's",
                    "say \"hi",
                    "  EOF",
                    "EOF ",
                    "cat <<B",
                    "$(",
                    " esac",
                    "done",
                    "# c",
                    "let d",
                    "`",
                ]);
                self.keep(body);
            }
            self.keep(end);
        }
        if !last.is_empty() {
            self.keep(last);
        }
    }
}

#[test]
fn a_new_indent_keeps_each_text_in_a_shell_script() {
    let mut dice = Dice(621);
    for _ in 0..3000 {
        let mut script = Script {
            dice: Dice(dice.0),
            text: String::new(),
            want: String::new(),
        };
        script.statements(0);
        dice.0 = script.dice.0;
        assert_eq!(
            reindented("sh", &script.text),
            script.want,
            "from\n{}",
            script.text
        );
    }
}

#[test]
fn what_a_yaml_text_and_a_shell_script_say_stays() {
    let yaml = |text: &str, width| {
        let keys = format!(":set sw={width} et inde=yaml\rgg=G");
        let text = edit(text.as_bytes(), keys.as_bytes()).editor.buffer.bytes();
        String::from_utf8(text).unwrap()
    };
    let text = "server:\n    options:\n        title: \"issue #1\"\n    port: 5432";
    let want = "server:\n  options:\n    title: \"issue #1\"\n  port: 5432\n";
    assert_eq!(yaml(text, 2), want);
    let text = "a:\n  b: |\n    c\n      \n    d";
    let want = "a:\n    b: |\n      c\n        \n      d\n";
    assert_eq!(yaml(text, 4), want);
    // What is not certain stays, and only that.
    let text = "a:\n  b: \"c\" d\n  e: 1\nf:\n  g: 1";
    let want = "a:\n  b: \"c\" d\n  e: 1\nf:\n    g: 1\n";
    assert_eq!(yaml(text, 4), want);
    let text = "if a; then\nlet n+=1; cat <<EOF\nb\n  c\nEOF\nd\nfi\n";
    let want = "if a; then\n    let n+=1; cat <<EOF\nb\n  c\nEOF\n    d\nfi\n";
    assert_eq!(reindented("sh", text), want);
}

/// A status line, a tab line, or a ruler can call functions that change what it is drawn from.
#[test]
fn a_line_of_the_screen_changes_nothing() {
    for option in [
        "statusline=%{S()}",
        "statusline=%{%S()%}",
        "rulerformat=%{S()}",
        "tabline=%!S()",
    ] {
        let mut vi = edit(
            b"one\ntwo\nthree",
            b":set hidden laststatus=2 showtabline=2 ruler\r",
        );
        let script = [
            "function! S()",
            "  for l in g:lines",
            "    silent! execute l",
            "  endfor",
            "  return 'drawn'",
            "endfunction",
            "let g:lines = ['call setline(1, 5)', '1delete', 'normal! x', 'normal! ggdG', 'undo', 'split', 'new']",
            "let g:lines += ['edit! vi-no-file', 'enew!', 'quit!', 'bdelete!', 'tabnew', 'set ts=3', 'let &sw=1']",
            "let g:lines += ['call getchar(0)', 'call cursor(3, 2)', 'call search(\"three\")', '2', 'call feedkeys(\"dd\")']",
            "let g:lines += ['call winrestview({\"topline\": 3})', 'wincmd s', 'startinsert', 'stopinsert', 'redraw']",
        ];
        let mut lines = script.join("\n").into_bytes();
        lines.push(b'\n');
        let path = std::env::temp_dir().join(format!("vi-drawn-{}", std::process::id()));
        std::fs::write(&path, &lines).unwrap();
        press(
            &mut vi,
            format!(":source {}\r:set {option}\r", path.display()).as_bytes(),
        );
        std::fs::remove_file(&path).unwrap();
        press(&mut vi, b"lx");
        // The insertion point stays while the arrow keys move it.
        press(&mut vi, b"iab\x1bjA");
        for key in [
            Key::Left,
            Key::Left,
            Key::Byte(b'c'),
            Key::Right,
            Key::Byte(b'd'),
        ] {
            vi.key(key, &mut io::sink());
            vi.frame(24, 40);
        }
        assert_eq!(
            vi.editor.buffer.bytes(),
            b"oabe\ntcwdo\nthree\n",
            "{option}"
        );
        assert_eq!((vi.windows.count(), vi.editor.number()), (1, 1), "{option}");
        assert_eq!((vi.editor.num("tabstop"), vi.pos.row), (8, 2), "{option}");
        let drawn = vi.frame(24, 40).0.concat();
        assert!(drawn.windows(5).any(|part| part == b"drawn"), "{option}");
    }
}

/// Control characters of a value do not reach the terminal, and wrong formats show nothing.
#[test]
fn the_values_of_a_ruler_show_as_text() {
    for value in ["\\\"a\\\\e[31mb\\\\nc\\\"", "\\\"a\\\\x9bb\\\""] {
        for option in ["rulerformat", "statusline"] {
            let mut vi = edit(b"one", b":set ruler\r");
            press(&mut vi, format!(":set {option}=%{{{value}}}\r").as_bytes());
            press(&mut vi, b":set laststatus=2\r");
            let without_ruler = vi.frame(24, 40).0.concat();
            press(&mut vi, b":set laststatus=0\r");
            for screen in [without_ruler, vi.frame(24, 40).0.concat()] {
                assert!(
                    !screen.windows(5).any(|part| part == b"\x1b[31m"),
                    "{option}"
                );
                assert!(
                    !screen.contains(&0x9b) && !screen.contains(&b'\n'),
                    "{option}"
                );
            }
        }
    }
    for format in ["%{%}", "%{%%}", "%{", "%(", &"%(".repeat(9000)] {
        let mut vi = edit(b"one", b"");
        press(
            &mut vi,
            format!(":set laststatus=2 statusline={format}\rx").as_bytes(),
        );
        assert_eq!(vi.editor.buffer.bytes(), b"ne\n");
    }
}

#[test]
fn an_expression_of_the_sandbox_for_a_register_runs_there_later_too() {
    for (way, runs) in [("sandbox ", false), ("", true)] {
        let out = std::env::temp_dir().join(format!("bu-vi-register-{}{runs}", std::process::id()));
        let mut vi = edit(b"one", b"");
        let call = format!("system('echo x >> {}')", out.display());
        press(
            &mut vi,
            format!(":{way}execute \"normal! \\\"={call}\\r\"\r").as_bytes(),
        );
        let _ = std::fs::remove_file(&out);
        // Without a new expression the last one runs again.
        press(&mut vi, b"\"=\rP");
        assert_eq!(std::fs::remove_file(&out).is_ok(), runs, "{way}");
    }
}

/// What is left after keys on three lines.
fn after_keys(keys: &[u8]) -> Vec<u8> {
    edit(b"one two\nthree\nfour", keys).editor.buffer.bytes()
}

#[test]
fn what_is_typed_takes_the_place_of_a_selection() {
    // With characters, lines, the last line, and a block.
    assert_eq!(after_keys(b"ghllX\x1b"), b"llXne two\nthree\nfour\n");
    assert_eq!(after_keys(b"ve\x07new\x1b"), b"new two\nthree\nfour\n");
    assert_eq!(after_keys(b"Vj\x07X\x1b"), b"Xfour\n");
    assert_eq!(after_keys(b"GgHX\x1b"), b"one two\nthree\nX\n");
    assert_eq!(after_keys(b"\x16j\x07X\x1b"), b"Xne two\nXhree\nfour\n");
    // Dot takes as much text again, Ctrl-R names the register, and Ctrl-O is for one command.
    assert_eq!(after_keys(b"ve\x07A\x1bj0."), b"A two\nAee\nfour\n");
    assert_eq!(
        after_keys(b"ve\x07\x12aA\x1b\"aP"),
        b"oneA two\nthree\nfour\n"
    );
    assert_eq!(after_keys(b"gh\x0feX\x1b"), b"X two\nthree\nfour\n");
    // Backspace deletes it.
    assert_eq!(after_keys(b"ve\x07\x08x"), b"two\nthree\nfour\n");
}

#[test]
fn mappings_of_select_mode() {
    let mapped = |command: &[u8], keys: &[u8]| {
        let keys = [b":", command, b"\r", keys].concat();
        after_keys(&keys)
    };
    // One of both modes acts as in Visual mode, and what is typed next replaces the selection.
    assert_eq!(
        mapped(b"vnoremap Q e", b"ghQX\x1b"),
        b"X two\nthree\nfour\n"
    );
    assert_eq!(
        mapped(b"vnoremap Q <Esc>", b"ghQX\x1b"),
        b"Xne two\nthree\nfour\n"
    );
    assert_eq!(
        mapped(b"vnoremap Q <Esc>gV", b"ghQx"),
        b"ne two\nthree\nfour\n"
    );
    assert_eq!(mapped(b"vnoremap Q d", b"ghQx"), b"e two\nthree\nfour\n");
    assert_eq!(
        mapped(b"xnoremap Q d", b"ghQ\x1b"),
        b"Qne two\nthree\nfour\n"
    );
    assert_eq!(
        mapped(b"snoremap Q <C-G>\"_d", b"ghQ"),
        b"ne two\nthree\nfour\n"
    );
    assert_eq!(
        mapped(b"inoremap Q new", b"ghQ\x1b"),
        b"newne two\nthree\nfour\n"
    );
}

#[test]
fn shifted_keys_select() {
    let keys = |setting: &[u8], keys: &[Key]| {
        let mut vi = edit(b"one two", &[b":set ", setting, b"\r"].concat());
        for key in keys {
            vi.key(key.clone(), &mut io::sink());
        }
        vi.editor.buffer.bytes()
    };
    let right = Key::Modified(Key::Right.into(), 1);
    let model = b"keymodel=startsel,stopsel selectmode=key";
    let typed = [right.clone(), right.clone(), Key::Byte(b'X'), Key::Escape];
    assert_eq!(keys(model, &typed), b"X two\n");
    let stopped = [right.clone(), right.clone(), Key::Right, Key::Byte(b'x')];
    assert_eq!(keys(model, &stopped), b"onetwo\n");
    let visual = [right.clone(), right, Key::Byte(b'd')];
    assert_eq!(keys(b"keymodel=startsel", &visual), b" two\n");
}

#[test]
fn completion_by_a_function() {
    let script = b":exe \"fu! C(f, b)\\nreturn a:f ? 0 : filter(['alpha', 'also', 'beta'], \
        'stridx(v:val, a:b) == 0')\\nendf\" | set cfu=C\r";
    let typed = |keys: &[u8]| {
        edit(b"", &[&script[..], keys].concat())
            .editor
            .buffer
            .bytes()
    };
    assert_eq!(typed(b"oal\x18\x15\x1b"), b"\nalpha\n");
    assert_eq!(typed(b"oal\x18\x15\x0e.\x1b"), b"\nalso.\n");
    assert_eq!(typed(b"oal\x18\x15\x05\x1b"), b"\nal\n");
    assert_eq!(typed(b"ozz\x18\x15y\x1b"), b"\nzzy\n");
}

#[test]
fn a_text_that_is_no_file_goes_as_its_options_say() {
    let said = |script: &[u8], shown: &[u8]| {
        let start: &[u8] = b":new|setlocal noswapfile\r:call setline(1, 'text')\r:";
        let end: &[u8] = b"\r:silent! only!\r:silent! %d _\r:call setline(1, ";
        edit(b"", &[start, script, end, shown, b")\r"].concat())
            .editor
            .buffer
            .bytes()
    };
    let state = b"[bufexists(2), bufloaded(2), buflisted(2), winnr('$')]";
    // Nobody saves it, and nobody is asked.
    assert_eq!(said(b"setl bt=nofile bh=wipe|q", state), b"0\n0\n0\n1\n");
    assert_eq!(said(b"setl bt=nofile bh=hide|q", state), b"1\n1\n1\n1\n");
    assert_eq!(
        said(b"setl bt=nofile bh=delete|hide", state),
        b"1\n0\n0\n1\n"
    );
    assert_eq!(
        said(b"setl bt=nowrite bh=unload|hide", state),
        b"1\n0\n0\n1\n"
    );
    // Without such a kind a changed text stays, where Vim lets it go.
    assert_eq!(said(b"setl bh=unload|hide", state), b"1\n1\n1\n1\n");
    // Text that would be lost keeps its window, and so does the kind of the text.
    assert_eq!(said(b"setl bh=wipe|q", b"[&bh, winnr('$')]"), b"wipe\n1\n");
    let error = b"setl bt=nofile|try|w|catch|let g:e = v:exception|endtry";
    assert_eq!(
        said(error, b"g:e"),
        b"Vim(write):E382: Cannot write, 'buftype' option is set\n"
    );
    // A new text is never of that kind.
    assert_eq!(said(b"setl bt=nofile|enew", b"'<' . &bt . '>'"), b"<>\n");
}

#[test]
fn help_opens_its_own_window() {
    let after = |keys: &[u8]| {
        let show = b":let g:at = [&bt, winnr('$'), matchstr(getline('.'), '\\*[^*]*\\*')]\r";
        let end = b":silent! only!\r:silent! enew!\r:call setline(1, g:at)\r";
        let shown = edit(b"wrap\n", &[keys, show, end].concat());
        shown.editor.buffer.bytes()
    };
    assert_eq!(after(b":help\r"), b"help\n2\n*help.txt*\n");
    assert_eq!(after(b":help :write\r"), b"help\n2\n*:w*\n");
    // A link leads on, and Ctrl-T goes back.
    let link = b":help help-contents\r/normal-index\r\x1d";
    assert_eq!(after(link), b"help\n2\n*normal-index*\n");
    assert_eq!(
        after(b":help quote0\r:help x\r\x14"),
        b"help\n2\n*quote0*\n"
    );
    assert_eq!(after(b":help\r:q\r"), b"\n1\n\n");
    // K asks for the word at the cursor, and an insertion ends for the help.
    assert_eq!(
        after(b":set kp=\r:help x\r:helpc\rK"),
        b"help\n2\n*'wrap'*\n"
    );
}

#[test]
fn a_function_reads_the_keys_after_it() {
    let after = |keys: &[u8]| {
        let shown = edit(b"", keys);
        shown.editor.buffer.bytes()
    };
    let read = b":nnoremap Q :let g:c = nr2char(getchar()) . nr2char(getchar())<CR>xyi<C-R>=g:c<CR>\rQ\x1b";
    assert_eq!(after(read), b"xy\n");
    let folder = b":e! /\r:call setline(1, v:errmsg)\r";
    assert_eq!(after(folder), b"\"/\" is a directory\n");
    // Keys that are fed come first, or last, or run at once.
    let fed = b":call feedkeys('b', 'n')|call feedkeys('a', 'in')|let c = nr2char(getchar()) . nr2char(getchar())\r";
    let show = b":call setline(1, c)\r";
    assert_eq!(after(&[fed.as_slice(), show].concat()), b"ab\n");
    let now = b":call feedkeys('ix', 'x')|call setline(2, mode() . getline(1))\r";
    assert_eq!(after(now), b"x\nnx\n");
    // <Cmd> gives the count to the command.
    let count = b":nnoremap Q <Cmd>call setline(1, v:count . '.' . v:prevcount)<CR>\r3Q";
    assert_eq!(after(count), b"3.0\n");
}

/// The empty line that an event borrows for its commands goes when they end.
#[test]
fn an_event_leaves_an_empty_text_empty() {
    let keys = b":au TextYankPost * let g:x = 1\rggVGdp";
    assert_eq!(edit(b"a\nb", keys).editor.buffer.bytes(), b"\na\nb\n");
    // Those of the start of the editor run before there is a command line.
    let mut ed = Editor::new(Options {
        ex: true,
        ..Default::default()
    });
    let mut say = |line: &str| {
        ed.command(line.as_bytes(), &mut std::io::empty(), &mut Vec::new())
            .unwrap();
    };
    say("au BufNewFile * setlocal indentexpr=0 indentkeys=0=done");
    ed.fire("BufNewFile", b"new", &mut Vec::new()).unwrap();
    let mut vi = Visual::new(ed);
    for b in *b"ido\rdone" {
        vi.key(
            if b == 13 { Key::Enter } else { Key::Byte(b) },
            &mut io::sink(),
        );
    }
    assert_eq!(vi.editor.buffer.bytes(), b"do\ndone\n");
}

/// What the text says after some keys, whose <CR>, <Esc>, <Tab>, and <C-R> are those keys.
fn typed(text: &[u8], keys: &str) -> String {
    let keys = keys
        .replace("<lt>Cmd>", "\x16<Cmd>")
        .replace("<lt>CR>", "\x16<CR\x16>");
    let keys = keys.replace("<CR>", "\r").replace("<Esc>", "\x1b");
    let keys = keys
        .replace("<Tab>", "\t")
        .replace("<C-R>", "\x12")
        .replace("<Up>", "\x10");
    let vi = edit(text, keys.as_bytes());
    let text = vi.editor.buffer.bytes();
    String::from_utf8(text)
        .unwrap()
        .trim_end()
        .replace('\n', "|")
}

/// Measured in Debian's Vim 9.1, but for curl, scp, and X = a:b, where it takes the tab away.
#[test]
fn a_recipe_gets_its_tab() {
    for (keys, left) in [
        ("all: x<CR>cmd<CR>cmd", "all: x|\tcmd|\tcmd"),
        ("all: x<CR>echo a: b<CR>cmd", "all: x|\techo a: b|\tcmd"),
        ("all: x<CR>cmd<CR>b: c<CR>cmd", "all: x|\tcmd|b: c|\tcmd"),
        (
            "all: x<CR>cmd \\<CR>more<CR>cmd",
            "all: x|\tcmd \\|\t\tmore|\tcmd",
        ),
        (
            "X := 1<CR>Y = \\<CR>a \\<CR>b<CR>Z = 1",
            "X := 1|Y = \\|    a \\|    b|Z = 1",
        ),
        (
            "ifdef X<CR>Y = 1<CR>else<CR>Y = 2<CR>endif<CR>Z = 1",
            "ifdef X|\tY = 1|else|\tY = 2|endif|Z = 1",
        ),
        (
            "all: x<CR>cmd<CR>curl http://x",
            "all: x|\tcmd|\tcurl http://x",
        ),
        ("all: x<CR>cmd<CR>scp a:b c", "all: x|\tcmd|\tscp a:b c"),
        ("X = a:b<CR>Y = 1", "X = a:b|Y = 1"),
    ] {
        let keys = format!(":set inde=make indk=!^F,o,O,<:>,=else,=endif<CR>i{keys}<Esc>");
        assert_eq!(typed(b"", &keys), left, "{keys:?}");
    }
    // A target and what only make knows lose the tab, which Vim leaves: make would take them for
    // a command of the rule above. What a shell knows too keeps it, such as else, where Vim does not.
    for (keys, left) in [
        (".PHONY: test<CR>test:<CR>cmd", ".PHONY: test|test:|\tcmd"),
        ("a:<CR>b: c<CR>d :<CR>cmd", "a:|b: c|d :|\tcmd"),
        ("a:<CR>X = 1<CR>Y = 2", "a:|X = 1|Y = 2"),
        (
            "a:<CR>x<CR>SOME_LONG_NAME ?= 1<CR>b",
            "a:|\tx|SOME_LONG_NAME ?= 1|b",
        ),
        (
            "a:<CR>X=1 cmd<CR>echo ==<CR># x",
            "a:|\tX=1 cmd|\techo ==|\t# x",
        ),
        ("a:<CR>while :; do x; done", "a:|\twhile :; do x; done"),
        ("a:<CR>x<CR>include y<CR>z", "a:|\tx|include y|z"),
        ("a:<CR>included<CR>endif", "a:|\tincluded|\tendif"),
        (
            "a:<CR>if x; then<CR>y<CR>else<CR>z<CR>fi",
            "a:|\tif x; then|\ty|\telse|\tz|\tfi",
        ),
        (
            "a:<CR>if x; then y; \\<CR>else z; fi<CR>b",
            "a:|\tif x; then y; \\|\t\telse z; fi|\tb",
        ),
        (
            "a:<CR>x<CR>ifeq (b,c)<CR>y<CR>else<CR>z<CR>endif",
            "a:|\tx|ifeq (b,c)|\ty|else|\tz|endif",
        ),
        (
            "ifdef X<CR>a:<CR>if x; then<CR>y<CR>else<CR>z<CR>fi<CR>else<CR>a: b<CR>endif",
            "ifdef X|\ta:|\tif x; then|\ty|\telse|\tz|\tfi|else|a: b|endif",
        ),
    ] {
        let keys = format!(":set inde=make<CR>i{keys}<Esc>");
        assert_eq!(typed(b"", &keys), left, "{keys:?}");
    }
    // A line that is there keeps what it has, as a tab says what it is.
    assert_eq!(
        typed(b"all: x\n\tcmd\nX = 1\n", ":set inde=make<CR>gg=G"),
        "all: x|\tcmd|X = 1"
    );
}

/// Measured in Debian's Vim 9.1, for the first ones: win_execute, setwinvar, and getwinvar leave
/// the mode, the cursor, and the selection of the window where the user types.
#[test]
fn a_look_at_another_window_changes_nothing_in_this_one() {
    for (keys, left) in [
        (
            "iab<C-R>=win_execute(win_getid(2), 'normal! Gx')<CR>c<Esc>",
            "abcone two|three|our",
        ),
        (
            "A<C-R>=win_execute(win_getid(2), 'startinsert')<CR>Z<Esc>",
            "one twoZ|three|four",
        ),
        (
            "A<C-R>=win_execute(win_getid(2), 'normal! ggvG')<CR>Z<Esc>",
            "one twoZ|three|four",
        ),
        (
            "A<C-R>=col('.', win_getid(2))<CR>Z<Esc>",
            "one two1Z|three|four",
        ),
        (
            ":vnoremap Q <lt>Cmd>call win_execute(win_getid(2), 'normal! Gx')<lt>CR><CR>vllQd",
            " two|three|our",
        ),
        (
            ":vnoremap Q <lt>Cmd>call win_execute(win_getid(2), 'normal! ggVj')<lt>CR><CR>jVQd",
            "one two|four",
        ),
        (
            ":onoremap Q <lt>Cmd>call win_execute(win_getid(2), 'normal! Gx')<lt>CR><CR>dQw",
            "one two|three|our",
        ),
        // The window where someone types is closed there, and Insert mode goes on in the other.
        (
            "A<C-R>=win_execute(win_getid(2), 'wincmd w | close')<CR>Z<Esc>",
            "Zone two|three|four",
        ),
    ] {
        let keys = format!(":split<CR>{keys}");
        assert_eq!(typed(b"one two\nthree\nfour", &keys), left, "{keys:?}");
    }
}

#[test]
fn what_a_command_took_away_is_looked_up_again() {
    for (keys, left) in [
        // Another line to complete, and a choice of the one before.
        (":cnoremap Q <lt>Cmd>call setcmdline('s/one/X/')<lt>CR><CR>:se<Tab><Tab>Q<CR>", "X two|three|four"),
        // The history is shorter than where it was.
        (":s/one/1/<CR>:s/two/2/<CR>:cnoremap <expr> Q histdel(':')[1:]<CR>:<Up><Up><Up>Q<Up><Esc>x", " 2|three|four"),
        (":cnoremap Q <lt>Cmd>call setcmdline('s/one/X/')<lt>CR><CR>:se<Tab><Tab>Q<Tab><Esc>", "one two|three|four"),
        // A page closes another one before :tabonly comes to it.
        (":set hidden<CR>:tabnew<CR>:tabnew<CR>:tabnew<CR>:au TabClosed * ++once tabclose<CR>:tabonly<CR>:call setline(1, tabpagenr('$'))<CR>", "1"),
        (":call setline(2, screenstring(-1, -9223372036854775807 - 1) . 'x')<CR>", "one two|x|four"),
        // The places of :s///c are of a text that is gone.
        (":s/two/2/c<CR>:x<CR>", "one two|three|four"),
    ] {
        let _ = typed(b"one two\nthree\nfour", keys);
        assert_eq!(typed(b"one two\nthree\nfour", keys), left, "{keys:?}");
    }
    // Its first cell is where the tab starts, and its last one where the cursor is.
    let keys = ":call setline(3, string(screenpos(0, 1, 2)))<CR>";
    let place = "{'col': 2, 'curscol': 8, 'endcol': 8, 'row': 1}";
    assert_eq!(typed(b"a\tb\n\nx", keys), format!("a\tb||{place}"));
}

/// What an event does while a file is left, or a window opens for one, costs no other text.
#[test]
fn a_command_of_an_event_that_goes_elsewhere_costs_no_text() {
    let folder = std::env::temp_dir().join(format!("vi-elsewhere-{}", std::process::id()));
    std::fs::create_dir(&folder).unwrap();
    let file = folder.join("doc");
    let show = file.display();
    let start = format!(":set noswapfile<CR>:let g:first = bufnr()<CR>:new {show}<CR>ione<Esc>");
    let check =
        ":call writefile([len(getbufline(g:first, 1, '$')), getbufvar(g:first, '&mod')], $OUT)<CR>";
    let result = folder.join("out");
    let check = check.replace("$OUT", &format!("'{}'", result.display()));
    for keys in [
        // The file is saved by :q, and the event goes to the window with the other text.
        ":set awa<CR>:au BufWritePost * ++once wincmd w<CR>:q<CR>".to_string(),
        ":set awa<CR>:au BufWritePost * ++once wincmd w<CR>:e other<CR>".to_string(),
        // The new window has no file, and is not the one that is closed.
        ":au FileType help ++once wincmd w<CR>:help<CR>".to_string(),
        format!(":w<CR>:au BufReadCmd * ++once exe 'wincmd b' | throw 'no'<CR>:sp {show}2<CR>"),
    ] {
        let _ = std::fs::remove_file(&file);
        let _ = std::fs::remove_file(&result);
        typed(b"a\nb", &format!("Goc<Esc>{start}{keys}<Esc>{check}"));
        let left = std::fs::read_to_string(&result).unwrap_or_default();
        assert_eq!(left, "3\n1\n", "{keys:?}");
    }
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_question_ends_when_the_text_is_another_one() {
    let mut vi = edit(b"one two\nthree two", b":set noswapfile\r:%s/two/2/gc\r");
    vi.run_quietly(
        b"call timer_start(0, {-> deletebufline('%', 1)})",
        &mut io::sink(),
    )
    .unwrap();
    vi.pass_time(&mut io::sink());
    vi.frame(24, 80);
    vi.key(Key::Byte(b'y'), &mut io::sink());
    assert_eq!(vi.editor.buffer.bytes(), b"three two\n");
    // The next key is a command again.
    for key in b"0x" {
        vi.key(Key::Byte(*key), &mut io::sink());
    }
    assert_eq!(vi.editor.buffer.bytes(), b"hree two\n");
}

/// What a command of an event does while a text is saved to be left is in the editor or in a file
/// afterward, also after a !, which was given before that.
#[test]
fn a_command_that_saves_and_leaves_looks_at_the_texts_again() {
    let folder = std::env::temp_dir().join(format!("vi-saves-{}", std::process::id()));
    std::fs::create_dir(&folder).unwrap();
    let folder = folder.canonicalize().unwrap();
    let show = folder.display().to_string();
    let read = |name: &str| std::fs::read_to_string(folder.join(name)).unwrap();
    let leaves = [
        "wq",
        "wq!",
        "x",
        "x!",
        "normal! ZZ",
        "wn",
        "wn!",
        "wN",
        "wN!",
        "wqall",
        "wqall!",
        "xall",
        "xall!",
        "set awa | q",
        "set awa | qall",
        "set awa | n",
        "set aw | n",
        "set awa | e DIR/c",
        "set awa | close",
    ];
    // What the event does, and what the texts a and b are then.
    let events = [
        ("call setbufline('DIR/a', 1, 'late')", "late", "more b"),
        ("call setbufline('DIR/b', 1, 'late')", "more a", "late"),
        ("wincmd p", "more a", "more b"),
        (
            "if tabpagenr('$') > 1 | tabnext | endif",
            "more a",
            "more b",
        ),
        ("close", "more a", "more b"),
        ("wincmd p | close!", "more a", "more b"),
    ];
    for (leave, event) in leaves
        .iter()
        .flat_map(|leave| events.map(|event| (leave, event)))
    {
        for (when, opens) in [("Pre", "sp"), ("Post", "sp"), ("Post", "tab sp")] {
            for name in ["a", "b", "c"] {
                std::fs::write(folder.join(name), name).unwrap();
            }
            let mut vi = edit(b"", b":set noswapfile nohidden\r");
            let mut run = |line: &str| vi.run_quietly(line.as_bytes(), &mut io::sink());
            let (does, a, b) = event;
            for line in [
                "args! DIR/c DIR/a DIR/c",
                "n",
                "s/^/more /",
                &format!("{opens} DIR/b"),
                "s/^/more /",
                "wincmd p | if tabpagenr('$') > 1 | tabprevious | endif",
                &format!("au BufWrite{when} a {does}"),
            ] {
                run(&line.replace("DIR", &show)).unwrap();
            }
            let _ = run(&leave.replace("DIR", &show));
            let what = format!("{opens}, {leave}, {when}, {does}");
            let ends = vi.editor.done();
            let mut run = |line: &str| vi.run_quietly(line.as_bytes(), &mut io::sink());
            let line = |name| format!("getbufline('{show}/{name}', 1)");
            let all = format!("{} + ['-'] + {}", line("a"), line("b"));
            run("au!").unwrap();
            run(&format!("call writefile({all}, '{show}/held')")).unwrap();
            let held = read("held");
            let (here, there) = held.split_once("-\n").unwrap();
            for (name, text, held) in [("a", a, here), ("b", b, there)] {
                let saved = read(name).trim_end() == text;
                assert!(
                    saved || !ends && held.trim_end() == text,
                    "{what}: {name} is {held:?}"
                );
            }
        }
    }
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn text_that_is_not_saved_stays_whatever_bufhidden_says() {
    let folder = std::env::temp_dir().join(format!("vi-hidden-{}", std::process::id()));
    std::fs::create_dir(&folder).unwrap();
    let file = folder.join("doc");
    std::fs::write(&file, "one\n").unwrap();
    for kind in ["wipe", "delete", "unload"] {
        for (leave, stays) in [
            ("hide", true),
            ("hide enew", true),
            ("only", true),
            ("close", true),
            ("enew!", false),
            ("close!", false),
        ] {
            let mut vi = edit(b"other", b":set noswapfile\r");
            let mut run = |line: &str| vi.run_quietly(line.as_bytes(), &mut io::sink());
            run(&format!(
                "split {} | set bufhidden={kind} | let g:n = bufnr()",
                file.display()
            ))
            .unwrap();
            run("call setline(1, 'changed')").unwrap();
            if leave == "only" {
                run("wincmd w").unwrap();
            }
            let _ = run(leave);
            let text = "call setline(1, getbufline(g:n, 1) + ['gone'])";
            run(&format!("exe 'sp | ene! | set bh= bt=nofile' | {text}")).unwrap();
            let line = vi.editor.buffer.line(1).unwrap();
            assert_eq!(
                line,
                if stays { &b"changed"[..] } else { b"gone" },
                "{kind} {leave}"
            );
        }
        // The same without a name, unless buftype says that nobody saves it.
        for (new, leave, stays) in [
            ("new", "hide", true),
            ("new", "hide enew", true),
            ("new", "only", true),
            ("new", "close", true),
            ("new", "close!", false),
            ("new | set bt=nofile", "hide", false),
            ("new | set bt=nowrite", "hide", false),
        ] {
            let mut vi = edit(b"other", b":set noswapfile\r");
            let mut run = |line: &str| vi.run_quietly(line.as_bytes(), &mut io::sink());
            run(&format!("{new} | set bufhidden={kind} | let g:n = bufnr()")).unwrap();
            run("call setline(1, 'changed')").unwrap();
            if leave == "only" {
                run("wincmd w").unwrap();
            }
            let _ = run(leave);
            run("let g:held = getbufline(g:n, 1) == ['changed']").unwrap();
            run("exe 'sp | ene! | set bh= bt=nofile' | call setline(1, g:held)").unwrap();
            let line = vi.editor.buffer.line(1).unwrap();
            assert_eq!(
                line,
                if stays { b"1" } else { b"0" },
                "{new} {kind} {leave}"
            );
        }
    }
    std::fs::remove_dir_all(folder).unwrap();
}
