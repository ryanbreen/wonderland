use super::*;
use std::{
    fs,
    os::unix::ffi::OsStrExt,
    os::unix::fs::{symlink, MetadataExt, PermissionsExt},
};

#[test]
fn ex_filter_merges_streams_and_reports_completion() {
    let mut e = Editor::new(Options {
        ex: true,
        ..Default::default()
    });
    e.load(b"doc", b"old\n", Default::default());
    let mut out = Vec::new();
    e.command(
        br"%!printf 'first\r\n'; printf 'err\r\n' >&2; printf 'last\r.'",
        &mut io::empty(),
        &mut out,
    )
    .unwrap();
    assert_eq!(e.buffer.bytes(), b"first\nerr\nlast\r.\n");
    assert_eq!(out, b"");
    assert_eq!(e.take_note(), "");
    assert!(e
        .command(b"%!echo bad >&2; exit 1", &mut io::empty(), &mut out)
        .is_err());
    assert!(out.starts_with(b"bad\n"));
}

#[test]
fn a_sourced_file_goes_on_after_a_line_that_fails_and_marks_what_each_line_changed() {
    with_file(
        "source",
        b"foo\n1,2s/$/x/\n'[,']s/x/y/\n3s/$/z/\n'[s/z/!/\nbar\n",
        |e, dir| {
            e.ask = true;
            e.load(b"text", b"a\nb\nc\n", Default::default());
            let name = dir.join("doc");
            let mut out = Vec::new();
            e.command(
                &[b"source ", name.as_os_str().as_bytes()].concat(),
                &mut io::empty(),
                &mut out,
            )
            .unwrap();
            assert_eq!(e.buffer.bytes(), b"ay\nby\nc!\n");
            let place = format!("Error detected while processing {}:", name.display());
            let foo = "line    1:\nE492: Not an editor command: foo";
            let bar = "line    6:\nE492: Not an editor command: bar";
            assert_eq!(
                String::from_utf8_lossy(&out),
                format!("{place}\n{foo}\n{bar}\n")
            );
            e.buffer.undo().unwrap();
            assert_eq!(e.buffer.bytes(), b"a\nb\nc\n");
        },
    );
}

#[test]
fn ex_cd_protects_modified_relative_path() {
    let mut e = Editor::new(Options {
        ex: true,
        ..Default::default()
    });
    e.load(b"doc", b"original\n", Default::default());
    let mut out = io::sink();
    e.command(b"a", &mut &b"x\n.\n"[..], &mut out).unwrap();
    // Stay in the test process's directory even if the guard fails.
    let plain = e.command(b"cd .", &mut io::empty(), &mut out);
    let forced = e.command(b"cd! .", &mut io::empty(), &mut out);
    assert_eq!((plain, forced), (Err(MODIFIED), Ok(())));
    e.name = b"/doc".to_vec();
    e.command(b"chdir .", &mut io::empty(), &mut out).unwrap();
}

#[test]
fn ex_requires_force_after_rename_or_in_readonly_mode() {
    // POSIX.1-2024 ex, Write, rules 2 and 5 (including append).
    let path = std::env::temp_dir().join(format!("ex-write-{}", std::process::id()));
    let name = path.as_os_str().as_bytes();
    fs::write(&path, b"old\n").unwrap();
    let mut e = Editor::new(Options {
        ex: true,
        readonly: true,
        ..Default::default()
    });
    let mut out = Vec::new();
    e.buffer.load(b"other\n", false);
    e.file_command(b'f', None, name, false, &mut out).unwrap();
    let appended = e.command(b"write >>", &mut io::empty(), &mut out);
    e.options.readonly = false;
    let renamed = e.command(b"write", &mut io::empty(), &mut out);
    let data = fs::read(&path).unwrap();
    e.command(b"write!", &mut io::empty(), &mut out).unwrap();
    let saved = fs::read(&path).unwrap();
    fs::remove_file(&path).unwrap();
    assert!(appended.is_err() && renamed.is_err());
    assert_eq!(data, b"old\n");
    assert_eq!(saved, b"other\n");
}

#[test]
fn a_terminal_gets_no_control_sequences_from_a_text() {
    let text = b"a\x1b[1m\tb\x7f\xc2\x9b2J\x9b\xc3\xa9\n";
    assert_eq!(without_controls(text), b"a^[[1m\tb^?<9b>2J<9b>\xc3\xa9\n");
}

#[test]
fn an_edit_after_a_save_in_the_same_change_is_not_saved() {
    // A save has a temporary name for each directory and process.
    let dir = std::env::temp_dir().join(format!("ex-global-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("doc");
    fs::write(&path, b"a\na\n").unwrap();
    let mut e = Editor::new(Options {
        ex: true,
        ..Default::default()
    });
    let mut out = Vec::new();
    e.open(path.as_os_str().as_bytes(), &mut out).unwrap();
    e.command(b"g/a/s/a/b/|w|s/b/c/", &mut io::empty(), &mut out)
        .unwrap();
    let saved = fs::read(&path).unwrap();
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(saved, b"c\nb\n");
    assert_eq!(e.buffer.bytes(), b"c\nc\n");
    assert!(e.buffer.modified());
}

#[test]
fn copies_that_an_earlier_build_preserved_come_back() {
    let dir = std::env::temp_dir().join(format!("ex-recover-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    let name = dir.join("doc");
    let mut e = Editor::new(Options {
        ex: true,
        script: true,
        ..Default::default()
    });
    let mut out = Vec::new();
    let set = [b"set directory=", dir.as_os_str().as_bytes()].concat();
    e.command(&set, &mut io::empty(), &mut out).unwrap();
    for (signature, time) in [("Wonderland", 1u128), ("Breenix", 2), ("Another", 3)] {
        let text = format!("{signature}\n");
        let record = [
            format!("{signature} ex recovery 1\n").as_bytes(),
            &time.to_le_bytes(),
            &(text.len() as u64).to_le_bytes(),
            name.as_os_str().as_bytes(),
            b"\0",
            text.as_bytes(),
        ]
        .concat();
        let path = dir.join(format!(".bu-ex-1-{time}"));
        fs::write(&path, record).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let listed = e.list_recovery(&mut out);
    let recovered = e.recover(name.as_os_str().as_bytes(), false);
    fs::remove_dir_all(dir).unwrap();
    assert_eq!((listed, recovered), (Ok(()), Ok(())));
    // /var/tmp can have copies of other files.
    let own = |line: &&[u8]| *line == name.as_os_str().as_bytes();
    assert_eq!(out.split(|&b| b == b'\n').filter(own).count(), 2);
    assert_eq!(e.buffer.bytes(), b"Breenix\n");
}

#[test]
fn what_a_command_for_an_event_changes_after_the_write_is_not_saved() {
    with_file("events", b"one\n", |e, dir| {
        run(e, "au BufWritePost * s/$/late/").unwrap();
        run(e, format!("saveas {}", dir.join("new").display())).unwrap();
        assert_eq!(fs::read(dir.join("new")).unwrap(), b"one\n");
        assert!(e.name.ends_with(b"/new") && e.buffer.modified());
        assert_eq!(run(e, "q"), Err(super::MODIFIED));
        // What another file is written for has to be the text that the write was for.
        fs::write(dir.join("b"), "b\n").unwrap();
        run(e, "au! BufWritePost").unwrap();
        run(
            e,
            format!("au BufWritePre * e! {}", dir.join("b").display()),
        )
        .unwrap();
        assert!(run(e, "w!").is_err());
        assert_eq!(fs::read(dir.join("new")).unwrap(), b"one\n");
        assert_eq!(fs::read(dir.join("b")).unwrap(), b"b\n");
    });
}

#[test]
fn a_file_that_was_not_known_before_has_its_modeline() {
    with_file("modeline", b"one\n", |e, dir| {
        fs::write(dir.join("b"), "# vim: ts=3\n").unwrap();
        run(e, "set modeline").unwrap();
        run(e, format!("e {}", dir.join("b").display())).unwrap();
        assert_eq!(e.num("tabstop"), 3);
    });
}

#[test]
fn a_modeline_runs_no_expression() {
    with_file("expression", b"one\n", |e, dir| {
        run(e, "set modeline").unwrap();
        for option in ["fde=1", "foldtext=1", "stl=x", "indentexpr="] {
            fs::write(dir.join("b"), format!("# vim: {option} fdm=marker\n")).unwrap();
            // The rest of the line does not count either.
            run(e, format!("e {}", dir.join("b").display())).unwrap();
            let values = [
                "foldmethod",
                "foldexpr",
                "foldtext",
                "statusline",
                "indentexpr",
            ];
            let values = values.map(|name| e.value(name).to_vec());
            let default: [&[u8]; 5] = [b"manual", b"0", b"foldtext()", b"", b""];
            assert_eq!(values, default, "{option}");
        }
    });
}

#[test]
fn a_modeline_sets_only_what_is_on_the_list() {
    with_file("harmless", b"one\n", |e, dir| {
        run(e, "set modeline").unwrap();
        for asked in [
            "bt=nofile",
            "buftype=nofile",
            "bh=wipe",
            "bufhidden=unload",
            "bh=delete",
            "eiw=all",
            "noswf",
            "noswapfile",
            "ul=-1",
            "undolevels=-1",
            "udf",
            "invswf",
            "spf=x",
            "winfixbuf",
            "all&",
            "cp",
            "nocp",
            "ei=all",
            "hid",
            "bkc=no",
            "dir=",
            "modifie",
            "nomodified",
            "cfu=x",
            "path=x",
            "tags=x",
            "sh=x",
            "kp=x",
            "ff!",
            "aw",
        ] {
            fs::write(dir.join("b"), format!("# vim: {asked} ts=3\n")).unwrap();
            run(e, format!("set ts=5 | e! {}", dir.join("b").display())).unwrap();
            // The first that is refused ends the line, and one that all files share is passed
            // over.
            let passed = settings::passes_by(asked.as_bytes());
            assert_eq!(e.num("tabstop"), if passed { 3 } else { 5 }, "{asked}");
            let now = [
                "buftype",
                "bufhidden",
                "eventignorewin",
                "eventignore",
                "spellfile",
            ];
            assert!(now.iter().all(|name| e.value(name).is_empty()), "{asked}");
            let kept = (
                e.flag("swapfile"),
                e.flag("undofile"),
                e.signed("undolevels"),
            );
            assert_eq!(kept, (true, false, 1000), "{asked}");
        }
        fs::write(
            dir.join("b"),
            "# vim: ts=3 sw=2 et tw=70 ft=sh fdm=marker noma ff=unix\n",
        )
        .unwrap();
        run(e, format!("e! {}", dir.join("b").display())).unwrap();
        assert_eq!(
            (e.num("tabstop"), e.num("textwidth"), e.flag("modifiable")),
            (3, 70, false)
        );
    });
}

/// Each value that a command of an event gets as <amatch> can be put into a command there.
#[test]
fn a_name_in_a_modeline_is_no_command() {
    with_file("modeline-names", b"one\n", |e, dir| {
        run(e, "set modeline | let g:ran = 0").unwrap();
        run(
            e,
            "au Syntax,FileType * exe 'let g:kind = 1 \" ' . expand('<amatch>')",
        )
        .unwrap();
        for name in ["syntax", "syn", "filetype", "ft", "wincolor", "spelllang"] {
            for value in ["x\\|let\\ g:ran=1", "x/../y", "a\\ b", "$HOME", "`x`"] {
                fs::write(dir.join("b"), format!("# vim: {name}={value} ts=3\n")).unwrap();
                run(e, format!("set ts=5 | e! {}", dir.join("b").display())).unwrap();
                let held = (e.num("tabstop"), printed(e, "echo g:ran"));
                assert_eq!(held, (5, "0\n".into()), "{name}={value}");
            }
        }
        fs::write(dir.join("b"), "# vim: syn=c.doxygen ft=c++ ts=3\n").unwrap();
        run(e, format!("e! {}", dir.join("b").display())).unwrap();
        assert_eq!(e.value("syntax"), b"c.doxygen");
        fs::write(dir.join("b"), "# vim: spl=en_us,de@x wcr=Normal ts=3\n").unwrap();
        run(e, format!("e! {}", dir.join("b").display())).unwrap();
        assert_eq!(e.num("tabstop"), 3);
    });
}

#[test]
fn a_changed_text_of_a_file_is_a_loss_whatever_buftype_says() {
    for kind in ["nofile", "nowrite", "popup"] {
        with_file("loss", b"one\n", |e, _| {
            run(e, format!("set bt={kind} bh=wipe")).unwrap();
            assert!(run(e, "s/one/two/ | q").is_err() && !e.quit && e.buffer.modified());
            assert!(run(e, "e other").is_err() && run(e, "x").is_err());
            assert_eq!(e.buffer.bytes(), b"two\n");
            assert_eq!(run(e, "q!"), Ok(()));
        });
        // One that is in no file is nobody's loss, as in Vim.
        with_file("scratch", b"one\n", |e, _| {
            run(e, format!("ene | set bt={kind} | call setline(1, 'x')")).unwrap();
            assert!(!e.buffer.modified());
        });
    }
}

#[test]
fn a_modeline_cannot_ask_for_more_colors_than_the_user() {
    with_file("columns", b"one\n", |e, dir| {
        run(e, "set modeline synmaxcol=200").unwrap();
        for (asked, columns) in [("0", 200), ("201", 200), ("9", 9)] {
            let file = dir.join(asked);
            fs::write(&file, format!("# vim: smc={asked} ts=3\n")).unwrap();
            run(e, format!("e {}", file.display())).unwrap();
            assert_eq!((e.num("synmaxcol"), e.num("tabstop")), (columns, 3));
        }
    });
}

#[test]
fn what_comes_after_a_list_that_asks_waits_for_the_number() {
    with_file("pick", b"one\ntwo\n", |e, dir| {
        let tags = "foo\tother\t1\nfoo\tother\t2\n";
        fs::write(dir.join("tags"), tags).unwrap();
        fs::write(dir.join("other"), "1\n2\n").unwrap();
        run(e, format!("set tags={}/tags", dir.display())).unwrap();
        e.ask = true;
        run(e, "tselect foo | delete").unwrap();
        assert!(e.picks() && !e.buffer.modified());
        e.pick(Some(2), &mut io::sink()).unwrap();
        assert!(e.name.ends_with(b"/other"));
        assert_eq!(e.buffer.bytes(), b"1\n");
        run(e, "undo").unwrap();
        run(e, "tselect foo | delete").unwrap();
        e.pick(None, &mut io::sink()).unwrap();
        assert_eq!((e.buffer.bytes(), e.has_more()), (b"1\n2\n".into(), false));
    });
}

/// An editor with a file of its own in a new folder, which is there while the test runs.
pub(super) fn with_file(name: &str, text: &[u8], test: impl FnOnce(&mut Editor, &std::path::Path)) {
    let dir = std::env::temp_dir().join(format!("ex-{name}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    fs::write(dir.join("doc"), text).unwrap();
    let mut e = Editor::new(Options {
        ex: true,
        ..Default::default()
    });
    let path = dir.join("doc");
    e.open(path.as_os_str().as_bytes(), &mut io::sink())
        .unwrap();
    let test = std::panic::AssertUnwindSafe(|| test(&mut e, &dir));
    let result = std::panic::catch_unwind(test);
    fs::remove_dir_all(&dir).unwrap();
    result.unwrap();
}
pub(super) fn run(e: &mut Editor, line: impl AsRef<[u8]>) -> Result<()> {
    e.command(line.as_ref(), &mut io::empty(), &mut io::sink())
}

#[test]
fn copies_go_to_the_first_folder_of_a_list_that_takes_them() {
    with_file("folders", b"old\n", |e, dir| {
        for name in ["home", "home/swap", "a,b"] {
            fs::create_dir(dir.join(name)).unwrap();
        }
        let count = |name: &str| fs::read_dir(dir.join(name)).unwrap().count();
        let set = |e: &mut Editor, list: &str| {
            let list = list.replace('@', dir.to_str().unwrap());
            run(e, format!("set directory={list}")).unwrap();
        };
        run(e, "s/old/new/").unwrap();
        let mut preserve = |list: &str| {
            set(e, list);
            e.preserve().unwrap();
        };
        // Vim's reference manual, options.txt. Two slashes at the end are of no matter here.
        preserve("@/none,@/home/swap//,@/home");
        assert_eq!((count("home/swap"), count("home")), (1, 1));
        preserve("@/none,@/a\\\\,b,@/home");
        assert_eq!((count("a,b"), count("home")), (1, 1));
        // The dot is the folder of the file.
        preserve(".,@/home");
        assert_eq!((count(""), count("home")), (4, 1));
        set(e, "@/home/swap//,.");
        run(e, "recover").unwrap();
        assert_eq!(e.buffer.bytes(), b"new\n");
    });
}

#[test]
fn a_file_that_another_program_changed_is_not_written_without_force() {
    with_file("changed", b"old\n", |e, dir| {
        let doc = dir.join("doc");
        run(e, "s/old/mine/").unwrap();
        fs::write(&doc, b"theirs, longer\n").unwrap();
        assert_eq!(run(e, "w"), Err(files::CHANGED));
        assert_eq!(run(e, "x"), Err(files::CHANGED));
        assert_eq!(fs::read(&doc).unwrap(), b"theirs, longer\n");
        run(e, "w!").unwrap();
        run(e, "s/mine/again/|w").unwrap();
        assert_eq!(fs::read(&doc).unwrap(), b"again\n");
        // Nothing is lost where the file is gone.
        run(e, "s/again/more/").unwrap();
        fs::remove_file(&doc).unwrap();
        run(e, "w").unwrap();
        assert_eq!(fs::read(&doc).unwrap(), b"more\n");
    });
}

#[test]
fn ed_explains_the_last_error() {
    let mut e = Editor::new(Options::default());
    let mut out = Vec::new();
    e.diagnose(ADDRESS, &mut out).unwrap();
    e.command(b"h", &mut io::empty(), &mut out).unwrap();
    assert_eq!(out, b"?\nInvalid address\n");
}

#[test]
fn saveas_leaves_nothing_to_save_and_names_the_new_file() {
    with_file("saveas", b"old\n", |e, dir| {
        run(e, "s/old/new/").unwrap();
        run(e, format!("saveas {}/copy", dir.display())).unwrap();
        assert!(!e.buffer.modified());
        run(e, "s/new/next/").unwrap();
        assert_eq!(run(e, "q"), Err(MODIFIED));
        run(e, "w").unwrap();
        assert_eq!(fs::read(dir.join("copy")).unwrap(), b"next\n");
        assert_eq!(fs::read(dir.join("doc")).unwrap(), b"old\n");
    });
}

#[test]
fn only_write_sends_the_text_to_a_command() {
    // Measured in Vim: the others write a file whose name starts with !. The text of doc is
    // saved only when :saveas has made that file the current one.
    let name = format!("!true-{}", std::process::id());
    for (command, saved, made) in [
        ("w", false, false),
        ("saveas", true, true),
        ("wq", false, true),
        ("x", false, true),
        ("update", false, true),
        ("wnext", false, true),
    ] {
        with_file("pipe", b"old\n", |e, _| {
            run(e, "s/old/new/").unwrap();
            let _ = run(e, format!("{command} {name}"));
            let left = fs::read(&name);
            let _ = fs::remove_file(&name);
            assert_eq!(left.ok(), made.then(|| b"new\n".to_vec()), "{command}");
            assert_eq!(e.buffer.modified(), !saved, "{command}");
            assert!(!e.quit, "{command}");
            assert_eq!(run(e, "q").is_ok(), saved, "{command}");
        });
    }
}

#[test]
fn a_command_does_not_have_to_read_the_text_that_it_gets() {
    with_file("reader", &b"line\n".repeat(50000), |e, _| {
        assert_eq!(run(e, "w !true"), Ok(()));
    });
}

#[test]
fn ed_does_not_quit_after_it_sent_the_text_to_a_command() {
    let mut e = Editor::new(Options::default());
    e.buffer.load(b"one\ntwo\n", false);
    run(&mut e, "1d").unwrap();
    assert_eq!(run(&mut e, "wq !cat >/dev/null"), Err(MODIFIED));
    assert!(!e.quit);
    run(&mut e, "q").unwrap();
    assert!(e.quit);
}

/// An editor whose substitutions ask, as on the screen.
fn asking(text: &[u8], line: &str) -> Editor {
    let mut e = Editor::new(Options {
        ex: true,
        ..Default::default()
    });
    e.ask = true;
    e.buffer.load(text, false);
    run(&mut e, line).unwrap();
    e
}

#[test]
fn what_waits_for_answers_goes_with_the_question() {
    // The search for the second match takes too much work, so that it is refused.
    let text = [b"foo\n", &b"a".repeat(60)[..], b"bc\n"].concat();
    let refused = asking(&text, r"%s/foo\|\(a\+\)\+b\1c/bar/c|1d");
    let interrupted = asking(b"foo\nfoo\n", "%s/foo/bar/c|1d");
    for (mut e, key) in [(refused, b'y'), (interrupted, 3)] {
        assert!(e.has_more());
        assert!(e.reply(key).is_err());
        assert!(e.question().is_none() && !e.has_more());
        // The answers to another substitution do not run it.
        e.buffer.load(b"zip\nzip\n", false);
        run(&mut e, "%s/zip/zap/c").unwrap();
        assert_eq!(e.reply(b'a'), Ok(Some((2, 0))));
        assert!(!e.has_more());
        assert_eq!(e.buffer.bytes(), b"zap\nzap\n");
    }
}

#[test]
fn each_substitution_of_a_line_has_its_own_count() {
    // Measured: Vim says how many matches %s took, without those of the next command.
    let text = b"foo\nfoo\nx\nx\nx\nfoo\n";
    let mut e = asking(text, "%s/foo/bar/c|%s/x/y/c");
    assert_eq!(e.reply(b'a'), Ok(Some((6, 0))));
    assert_eq!(e.take_note(), "3 substitutions on 3 lines");
    e.go_on(&mut io::sink()).unwrap();
    assert_eq!(e.reply(b'l'), Ok(Some((3, 0))));
    assert_eq!(e.take_note(), "");
    // Those of :g are counted together, and said once.
    let mut e = asking(text, "g/foo/s/foo/bar/c|s/a/A/");
    for _ in 0..2 {
        assert!(e.reply(b'y').unwrap().is_some());
        assert_eq!(e.take_note(), "");
        e.go_on(&mut io::sink()).unwrap();
    }
    e.reply(b'y').unwrap();
    e.go_on(&mut io::sink()).unwrap();
    assert_eq!(e.take_note(), "6 substitutions on 6 lines");
}

#[test]
fn a_unique_sort_keeps_lines_that_differ_in_their_bytes() {
    with_file("sort", b"\xff\nB\n\xfe\nb\n\xff\n", |e, _| {
        run(e, "e ++bin").unwrap();
        run(e, "sort iu").unwrap();
        assert_eq!(e.buffer.bytes(), b"B\n\xfe\n\xff\n");
    });
}

/// The pinned Vim is from before :uniq, so that no case of the suite has it.
#[test]
fn uniq_drops_lines_that_are_like_the_one_before() {
    let text = b"a1\na1\nA1\nb2\nc2\nc3\na1\n";
    for (line, left) in [
        ("uniq", "a1 A1 b2 c2 c3 a1"),
        ("uniq i", "a1 b2 c2 c3 a1"),
        ("uniq!", "a1"),
        ("uniq u", "A1 b2 c2 c3 a1"),
        ("uniq! u", "a1"),
        ("uniq /./", "a1 b2 c3 a1"),
        ("uniq r /./", "a1 A1 b2 c2 a1"),
        ("2,3uniq i", "a1 a1 b2 c2 c3 a1"),
    ] {
        with_file("uniq", text, |e, _| {
            run(e, line).unwrap();
            let bytes = e.buffer.bytes();
            let lines = String::from_utf8(bytes).unwrap();
            assert_eq!(lines.trim_end().replace('\n', " "), left, "{line}");
        });
    }
}

/// What :options says each one is for is a text of its own, with their names.
#[test]
fn the_list_of_options_names_only_those_that_are_there() {
    for line in include_str!("options.txt").lines() {
        let Some((name, _)) = line.split_once('\t') else {
            continue;
        };
        let known = crate::settings::names(name.as_bytes(), false);
        assert!(known.contains(&name), "{name}");
    }
}

/// A file can include itself, or two each other.
#[test]
fn files_that_include_each_other_are_read_once() {
    with_file("includes", b"", |e, dir| {
        let write = |name: &str, text: &str| fs::write(dir.join(name), text).unwrap();
        write("a.h", "#include \"b.h\"\n#define one\n");
        write("b.h", "#include \"a.h\"\n#include \"b.h\"\n#define two\n");
        write("main", "#include \"a.h\"\n#include \"b.h\"\nthree\n");
        run(e, format!("e {}", dir.join("main").display())).unwrap();
        let lines = e.lines_included(false).unwrap();
        let texts: Vec<_> = lines.iter().map(|line| &line.text[..]).collect();
        assert_eq!(texts, [&b"#define two"[..], b"#define one", b"three"]);
    });
}

#[test]
fn a_sort_takes_what_is_no_number_last() {
    with_file("nan", b"nan\n2\n-inf\nnan\n1\n", |e, _| {
        run(e, "sort f").unwrap();
        assert_eq!(e.buffer.bytes(), b"-inf\n1\n2\nnan\nnan\n");
    });
}

#[test]
fn history_groups_global_edits_and_preserves_registers() {
    let mut e = Editor::new(Options::default());
    let mut out = Vec::new();
    e.run(
        &mut &b"a\nax\nb\nax\n.\n2ka\n2y\ng/x/d\n1x\nu\nu\n'ap\n,p\nQ\n"[..],
        &mut out,
    )
    .unwrap();
    assert_eq!(out, b"b\nax\nb\nax\n");
    e.buffer.redo().unwrap();
    assert_eq!(e.buffer.bytes(), b"b\n");
    e.buffer.redo().unwrap();
    assert_eq!(e.buffer.bytes(), b"b\nb\n");
}

#[test]
fn every_state_of_the_text_can_be_reached_from_every_other() {
    let mut e = Editor::new(Options {
        ex: true,
        ..Options::default()
    });
    e.buffer.levels = Some(isize::MAX);
    e.buffer.load(b"one\ntwo\n", false);
    let mut states = vec![e.buffer.bytes()];
    let mut parents = vec![0];
    let mut seed = 7_usize;
    let mut next = |n: usize| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345) & 0x7fff_ffff;
        (seed >> 8) % n
    };
    for turn in 0..2000 {
        let here = e.buffer.state();
        match next(4) {
            0 | 1 => {
                let at = next(e.buffer.len() + 1);
                let gone = next(e.buffer.len() - at + 1).min(2);
                e.buffer
                    .replace(at, gone, vec![format!("line {turn}").as_bytes().into()]);
                e.buffer.finish();
                states.push(e.buffer.bytes());
                parents.push(here);
            }
            2 => {
                let undone = e.buffer.undo().is_ok();
                assert_eq!(undone, here != 0);
                assert_eq!(e.buffer.state(), parents[here]);
            }
            _ => {
                let to = next(states.len());
                assert_eq!(e.buffer.go_to_state(to).is_some(), to != here);
                assert_eq!(e.buffer.state(), to);
            }
        }
        assert!(e.buffer.bytes() == states[e.buffer.state()], "turn {turn}");
    }
}

#[test]
fn empty_matches_advance_one_unit_including_malformed_bytes() {
    // In ex. In ed they do not advance, and a global change is refused. Vim 9.1 finds none
    // at the end of a line that it has searched: :s/x*/-/g makes -a-b-c of abc.
    let mut e = Editor::new(Options {
        ex: true,
        script: true,
        ..Options::default()
    });
    let mut out = Vec::new();
    e.run(&mut &b"a\n\xc3\xa9\xff\n.\ns/x*/_/gp\nq!\n"[..], &mut out)
        .unwrap();
    assert_eq!(out, b"_\xc3\xa9_\xff\n");
}

#[test]
fn failed_stage_and_linked_saves() {
    let dir = std::env::temp_dir().join(format!("bu-lines-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("doc");
    let link = dir.join("alias");
    fs::write(&path, b"old").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    let original = fs::metadata(&path).unwrap();
    let result = file::replace(&path, &Default::default(), |f| {
        f.write_all(b"partial")?;
        Err(io::ErrorKind::StorageFull.into())
    });
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::StorageFull);
    assert_eq!(fs::read(&path).unwrap(), b"old");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    symlink("doc", &link).unwrap();
    file::replace(&link, &Default::default(), |f| f.write_all(b"saved")).unwrap();
    assert!(link.is_symlink());
    let saved = fs::metadata(&path).unwrap();
    assert_ne!(original.ino(), saved.ino());
    assert_eq!(
        (original.mode(), original.uid(), original.gid()),
        (saved.mode(), saved.uid(), saved.gid())
    );
    fs::hard_link(&path, dir.join("second")).unwrap();
    file::replace(&path, &Default::default(), |f| f.write_all(b"x")).unwrap();
    assert_eq!(fs::read(dir.join("second")).unwrap(), b"x");
    assert_eq!(fs::metadata(&link).unwrap().ino(), saved.ino());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn omitted_addresses_follow_the_editor_dialect() {
    for (ex, cmd, expected) in [
        (false, "2,d", "a\nc\nd\n"),
        (false, "2;d", "a\nc\nd\n"),
        (false, ",d", ""),
        (true, ",d", "a\nb\nd\n"),
        (true, "2,d", "a\nd\n"),
        (true, "2;d", "a\nc\nd\n"),
    ] {
        let mut e = Editor::new(Options {
            ex,
            ..Default::default()
        });
        e.buffer.load(b"a\nb\nc\nd\n", false);
        e.buffer.dot = 3;
        e.command(cmd.as_bytes(), &mut io::empty(), &mut io::sink())
            .unwrap();
        assert_eq!(e.buffer.bytes(), expected.as_bytes(), "ex={ex} {cmd}");
    }
}

#[test]
fn writable_file_in_read_only_directory() {
    let dir = std::env::temp_dir().join(format!("bu-save-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("doc");
    fs::write(&path, b"original").unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    let failed = file::replace(&path, &Default::default(), |f| {
        f.write_all(b"partial")?;
        Err(io::ErrorKind::StorageFull.into())
    });
    let after_failure = fs::read(&path).unwrap();
    let saved = file::replace(&path, &Default::default(), |f| f.write_all(b"new"));
    let contents = fs::read(&path).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    fs::remove_dir_all(dir).unwrap();
    saved.unwrap();
    assert_eq!(failed.unwrap_err().kind(), io::ErrorKind::StorageFull);
    assert_eq!(after_failure, b"original");
    assert_eq!(contents, b"new");
}

#[test]
fn stream_write_follows_a_device_link() {
    let path = std::env::temp_dir().join(format!("bu-stream-{}", std::process::id()));
    symlink("/dev/null", &path).unwrap();
    let result = file::replace(&path, &Default::default(), |f| f.write_all(b"data\n"));
    assert!(path.is_symlink());
    fs::remove_file(path).unwrap();
    result.unwrap();
}

#[test]
fn ed_pipe_status_is_not_a_write_failure() {
    let mut e = Editor::new(Options::default());
    e.buffer.load(b"one\n", false);
    e.run(&mut &b"w !read line; exit 1\n1p\nq\n"[..], &mut io::sink())
        .unwrap();
    assert!(e.quit);
}

#[test]
fn addressed_join_preserves_ed_lines_and_history() {
    let mut e = Editor::new(Options::default());
    e.buffer.load(b"a\nb\nc\n", false);
    e.command(b"2j", &mut io::empty(), &mut io::sink()).unwrap();
    assert!(!e.buffer.modified());
    e.command(b"$j", &mut io::empty(), &mut io::sink()).unwrap();
    e.command(b"1p", &mut io::empty(), &mut io::sink()).unwrap();
    e.command(b"j", &mut io::empty(), &mut io::sink()).unwrap();
    assert_eq!(e.buffer.bytes(), b"ab\nc\n");
}

#[test]
fn bracket_delimiters_are_data_only_in_patterns() {
    let mut e = Editor::new(Options::default());
    e.buffer.load(b"a/b\nc/d\n", false);
    let mut out = Vec::new();
    e.run(
        &mut &b"/[/]/p\n1s/[][:digit:]/]/[/p\ng/[/]/d\nQ\n"[..],
        &mut out,
    )
    .unwrap();
    assert_eq!(out, b"a/b\na[b\n");
    assert_eq!(e.buffer.bytes(), b"a[b\n");
    e.options.ex = true;
    e.command(b"%s/[/|[]/X/|p", &mut io::empty(), &mut out)
        .unwrap();
    assert_eq!(e.buffer.bytes(), b"aXb\n");
}

#[test]
fn global_split_keeps_newlines_in_replacements_only() {
    let mut e = Editor::new(Options::default());
    e.buffer.load(b"one\ntwo\none more\n", false);
    let mut out = Vec::new();
    e.run(&mut &b"g/one/s/one/a\\\nb/\\\np\nQ\n"[..], &mut out)
        .unwrap();
    assert_eq!(out, b"b\nb more\n");
    assert_eq!(e.buffer.bytes(), b"a\nb\ntwo\na\nb more\n");
    e.buffer.undo().unwrap();
    assert_eq!(e.buffer.bytes(), b"one\ntwo\none more\n");
}

#[test]
fn a_line_break_ends_a_global_command_only_in_a_text_of_execute() {
    for (line, left) in [
        (
            &b"g/o/s/$/!/\\\ns/^/</\nq!\n"[..],
            &b"<one!\n<two!\nten\n"[..],
        ),
        (b"exe \"g/o/s/$/!/\\ns/^/</\"\nq!\n", b"one!\n<two!\nten\n"),
    ] {
        let mut e = Editor::new(Options {
            ex: true,
            ..Default::default()
        });
        e.buffer.load(b"one\ntwo\nten\n", false);
        e.run(&mut &line[..], &mut Vec::new()).unwrap();
        assert_eq!(e.buffer.bytes(), left);
    }
}

#[test]
fn ex_filename_expands_only_unquoted_percent() {
    let mut e = Editor::new(Options {
        ex: true,
        ..Default::default()
    });
    let mut out = Vec::new();
    assert!(e.command(b"f %.bak", &mut io::empty(), &mut out).is_err());
    e.name = b"my doc".to_vec();
    e.command(br"f %.\%.bak", &mut io::empty(), &mut out)
        .unwrap();
    assert_eq!(e.name, b"my doc.%.bak");
}

#[test]
fn ex_replacement_reuses_captures_and_applies_case_escapes() {
    let mut e = Editor::new(Options {
        ex: true,
        ..Default::default()
    });
    e.buffer.load(b"one\nTwo\nthree\n", false);
    for cmd in [
        r"1s/one/[\U&\e]/",
        r"2s/Two/~/",
        r"3s/\(th\)ree/\u\1\LREE\E-\lX-\~/",
    ] {
        e.command(cmd.as_bytes(), &mut io::empty(), &mut io::sink())
            .unwrap();
    }
    assert_eq!(e.buffer.bytes(), b"[ONE]\n[TWO]\nThree-x-~\n");
}

#[test]
fn a_shell_command_quotes_a_name_that_is_more_than_text_there() {
    for (name, command, shown) in [
        ("2", "!: %</dev/null", ": '2'</dev/null\n"),
        ("2", "!: %>/dev/null", ": '2'>/dev/null\n"),
        ("2", "!: %", ": '2'\n"),
        ("2", "!: % >/dev/null", ": 2 >/dev/null\n"),
        ("a.2", "!: %>/dev/null", ": a.2>/dev/null\n"),
        ("a=b", "!: %", ": 'a=b'\n"),
        ("a b", "!: %", ": 'a b'\n"),
    ] {
        let mut e = Editor::new(Options::default());
        e.name = name.into();
        let mut out = Vec::new();
        e.command(command.as_bytes(), &mut io::empty(), &mut out)
            .unwrap();
        let first = out.split_inclusive(|&b| b == b'\n').next();
        assert_eq!(first, Some(shown.as_bytes()), "{name} in {command}");
    }
}

/// What a command prints.
pub(super) fn printed(e: &mut Editor, line: &str) -> String {
    let mut out = Vec::new();
    e.command(line.as_bytes(), &mut io::empty(), &mut out)
        .unwrap();
    String::from_utf8(out).unwrap()
}

#[test]
fn text_that_another_file_hides_is_not_lost() {
    with_file("hidden", b"one\ntwo\nthree\n", |e, dir| {
        let doc = dir.join("doc").display().to_string();
        let other = dir.join("other").display().to_string();
        fs::write(&other, "four\n").unwrap();
        run(e, "2s/two/2/").unwrap();
        run(e, "3ka").unwrap();
        assert_eq!(run(e, format!("e {other}")), Err(MODIFIED));
        assert_eq!(e.buffer.bytes(), b"one\n2\nthree\n");
        run(e, "set hidden").unwrap();
        run(e, format!("e {other}")).unwrap();
        assert_eq!(e.buffer.bytes(), b"four\n");
        run(e, "setlocal readonly").unwrap();
        // Spaces fill the column of the names, so how many there are depends on the folder.
        let list = printed(e, "ls");
        let lines = list
            .lines()
            .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "));
        assert_eq!(
            lines.collect::<Vec<_>>(),
            [
                format!("1 #h + \"{doc}\" line 2"),
                format!("2 %a= \"{other}\" line 1"),
            ]
        );
        // The editor does not end with it, and shows it.
        assert!(run(e, "q").is_err());
        assert!(!e.done());
        assert_eq!((e.number(), e.readonly()), (1, false));
        assert_eq!(e.buffer.marked(b'a'), Ok((3, 0)));
        e.buffer.undo().unwrap();
        assert_eq!(e.buffer.bytes(), b"one\ntwo\nthree\n");
        run(e, "b other").unwrap();
        assert!(e.readonly());
    });
}

#[test]
fn a_deleted_buffer_asks_for_its_text_and_leaves_its_marks() {
    with_file("deleted", b"one\ntwo\nthree\n", |e, dir| {
        let other = dir.join("other").display().to_string();
        fs::write(&other, "four\n").unwrap();
        run(e, format!("badd {other}")).unwrap();
        run(e, "3mark A").unwrap();
        run(e, "1d").unwrap();
        assert!(run(e, "bd").is_err());
        assert_eq!(e.number(), 1);
        run(e, "bd!").unwrap();
        assert_eq!((e.number(), e.buffer.bytes()), (2, b"four\n".to_vec()));
        assert_eq!(printed(e, "ls").lines().count(), 1);
        assert_eq!(printed(e, "ls!").lines().count(), 2);
        // The mark was in line 3 of the file, which is line 2 of the text that is lost.
        assert_eq!(e.far_mark(b'A'), Some((1, (2, 0))));
        run(e, "b1").unwrap();
        assert_eq!(e.buffer.bytes(), b"one\ntwo\nthree\n");
        run(e, "bw 2").unwrap();
        assert_eq!(printed(e, "ls!").lines().count(), 1);
        assert!(run(e, "b2").is_err());
    });
}

#[test]
fn only_a_text_that_is_the_whole_file_replaces_it() {
    // The ways to write. ZZ is x, and the commands after Q are these too.
    let ways = [
        "w",
        "wq",
        "x",
        "wall",
        "update",
        "wnext",
        "set autowrite|next",
        "set autowrite|!true",
    ];
    // What was done before, and the file then. More than one append gives no right either.
    let done = [
        (
            "enew!|r DIR/doc|w >>DIR/old|w >>DIR/old",
            "keep\none\ntwo\none\ntwo\n",
        ),
        ("f DIR/old|w >>|w >>", "keep\none\ntwo\none\ntwo\n"),
        ("f DIR/old|1w!", "one\n"),
        ("e DIR/old|w >>|w >>", "keep\nkeep\nkeep\n"),
        ("e DIR/old|s/$/ it/|1w >>", "keep\nkeep it\n"),
        ("e DIR/old|!echo more >>DIR/old", "keep\nmore\n"),
    ];
    for (before, left) in done {
        for way in ways {
            with_file("whole", b"one\ntwo\n", |e, dir| {
                let at = dir.display().to_string();
                let old = dir.join("old");
                fs::write(&old, "keep\n").unwrap();
                // Then :w >> gives the text the name.
                e.compatible = true;
                run(e, before.replace("DIR", &at)).unwrap();
                e.arguments = vec![
                    e.name.clone(),
                    dir.join("doc").as_os_str().as_bytes().into(),
                ];
                run(e, "s/$/!/").unwrap();
                let text = e.buffer.bytes();
                assert!(run(e, way).is_err(), "{before}, then {way}");
                assert_eq!(
                    fs::read_to_string(&old).unwrap(),
                    left,
                    "{before}, then {way}"
                );
                assert!(!e.done() && e.buffer.bytes() == text);
                // All of it has gone there, and it can go there again.
                run(e, "w!").unwrap();
                run(e, "s/$/!/").unwrap();
                let text = e.buffer.bytes();
                // The editor does not leave yet, because of the file that nobody has seen.
                let _ = run(e, way);
                assert_eq!(fs::read(&old).unwrap(), text, "{before}, then {way}");
            });
        }
    }
}

/// The files a, b, and c in the argument list, each with its name as its text.
fn with_list(name: &str, test: impl FnOnce(&mut Editor)) {
    with_file(name, b"", |e, dir| {
        let mut names = String::new();
        for name in ["a", "b", "c"] {
            fs::write(dir.join(name), format!("{name}\n")).unwrap();
            names += &format!(" {}", dir.join(name).display());
        }
        run(e, format!("args{names}")).unwrap();
        test(e);
    });
}
/// The texts of the files in the argument list.
fn listed_texts(e: &Editor) -> Vec<String> {
    let read = |name: &Vec<u8>| fs::read_to_string(std::ffi::OsStr::from_bytes(name)).unwrap();
    e.arguments.iter().map(read).collect()
}

#[test]
fn a_file_of_the_list_whose_buffer_is_gone_gets_another() {
    with_list("gone", |e| {
        run(e, "bwipeout b").unwrap();
        run(e, "argdo s/$/!/|w").unwrap();
        assert_eq!(listed_texts(e), ["a!\n", "b!\n", "c!\n"]);
        // Measured: this is no end of the list either.
        run(e, "argdo s/!/?/|w|bwipeout").unwrap();
        assert_eq!(listed_texts(e), ["a?\n", "b?\n", "c?\n"]);
    });
}

#[test]
fn the_place_in_the_list_moves_only_with_the_file() {
    with_list("place", |e| {
        run(e, "bwipeout b").unwrap();
        run(e, "s/$/!/").unwrap();
        assert_eq!(run(e, "2argdo 1p"), Err(MODIFIED));
        assert_eq!((e.index, e.buffer.bytes()), (0, b"a!\n".to_vec()));
        // Measured: a file that was not reached gets no buffer.
        assert!(run(e, "buffer b").is_err());
        run(e, "w").unwrap();
        run(e, "next").unwrap();
        assert_eq!((e.index, e.buffer.bytes()), (1, b"b\n".to_vec()));
    });
}

#[test]
fn a_command_in_another_gets_the_answers_to_its_questions() {
    with_list("answers", |e| {
        for (line, mut answers, texts) in [
            (
                "argdo s/$/!/c|w",
                &b"y\nn\ny\n"[..],
                ["a!\n", "b\n", "c!\n"],
            ),
            ("hide s/$/?/c|w", b"y\n", ["a!\n", "b\n", "c!?\n"]),
            ("rewind +s/$/1/c|w", b"y\n", ["a!1\n", "b\n", "c!?\n"]),
            // The text of :append is in the list of :g, and the answers are not.
            (
                "g/a/a\nnew\n.\ns/new/old/c\nw",
                b"y\n",
                ["a!1\nold\n", "b\n", "c!?\n"],
            ),
        ] {
            let line = line.as_bytes();
            e.command(line, &mut answers, &mut io::sink()).unwrap();
            assert_eq!(
                (answers, &listed_texts(e)[..]),
                (&b""[..], &texts.map(String::from)[..])
            );
        }
    });
}

#[test]
fn a_shell_command_that_fails_to_start_leaves_the_last_one() {
    with_file("again", b"", |e, dir| {
        let out = dir.join("out");
        run(e, format!("!echo %:t >>{}", out.display())).unwrap();
        // There is no other file for the #.
        assert!(run(e, "!! #").is_err());
        run(e, "!!").unwrap();
        assert_eq!(fs::read_to_string(&out).unwrap(), "doc\ndoc\n");
    });
}

#[test]
fn a_g_after_a_name_that_starts_no_modifier_is_text() {
    with_file("modifier", b"one\n", |e, dir| {
        // Measured.
        for ending in [":g", ":gx", ":s"] {
            run(e, format!("w %{ending}")).unwrap();
            let name = dir.join(format!("doc{ending}"));
            assert_eq!(fs::read(name).unwrap(), b"one\n");
        }
    });
}

#[test]
fn a_file_with_carriage_returns_keeps_them_and_so_does_its_copy() {
    with_file("dos", b"one\r\ntwo\r\n", |e, dir| {
        let path = dir.join("doc");
        let name = path.as_os_str().as_bytes();
        run(e, format!("set directory={}", dir.display())).unwrap();
        run(e, "e!").unwrap();
        assert!(e.take_note().ends_with("\" [dos] 2L, 10B"));
        run(e, "s/$/!/").unwrap();
        assert_eq!(e.buffer.bytes(), b"one\ntwo!\n");
        e.preserve().unwrap();
        run(e, "e!").unwrap();
        e.recover(name, false).unwrap();
        assert_eq!(e.buffer.bytes(), b"one\ntwo!\n");
        run(e, "w!").unwrap();
        assert!(e.take_note().ends_with("\" [dos] 2L, 11B written"));
        assert_eq!(fs::read(&path).unwrap(), b"one\r\ntwo!\r\n");
        run(e, "set fenc=latin1 bomb noeol").unwrap();
        e.preserve().unwrap();
        run(e, "e!").unwrap();
        e.recover(name, false).unwrap();
        assert_eq!(e.value("fenc"), b"latin1");
        assert!(e.flag("bomb") && !e.flag("eol"));
        run(e, "e! | w!").unwrap();
        // The format alone is a change to save.
        run(e, "set ff=unix").unwrap();
        assert_eq!(run(e, "q"), Err(MODIFIED));
        run(e, "w").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"one\ntwo!\n");
    });
}

#[test]
fn a_file_gets_its_end_its_mark_and_its_encoding_back() {
    // Measured, except where a character does not fit: Vim writes another one then.
    for (file, commands, said, written) in [
        (&b"a\nb"[..], &[][..], "[noeol] 2L, 3B", &b"a\nb\n"[..]),
        (b"a\nb", &["set nofixeol"], "[noeol] 2L, 3B", b"a\nb"),
        (b"a\nb", &["set bin"], "[noeol] 2L, 3B", b"a\nb"),
        (b"a\r\nb\r\n", &["e ++bin"], "2L, 6B", b"a\r\nb\r\n"),
        (b"\xe9\n", &[], "[converted] 1L, 3B", b"\xe9\n"),
        (
            b"\xe9\r\n",
            &["set ff=unix"],
            "[converted][dos] 1L, 4B",
            b"\xe9\n",
        ),
        (
            b"\xe9\n",
            &["set fenc=utf-8"],
            "[converted] 1L, 3B",
            b"\xc3\xa9\n",
        ),
        (
            b"\xe9\n",
            &["s/$/\u{20ac}/"],
            "[converted] 1L, 3B",
            b"\xe9\n",
        ),
        (
            b"\xe9\xa4\n",
            &["e ++enc=latin9"],
            "[converted] 1L, 6B",
            b"\xe9\xa4\n",
        ),
        (
            b"\xff\xfea\0\n\0",
            &[],
            "[converted] 1L, 4B",
            b"\xff\xfea\0\n\0",
        ),
        (b"\xef\xbb\xbfa\n", &[], "1L, 5B", b"\xef\xbb\xbfa\n"),
        (b"\xef\xbb\xbfa\n", &["set nobomb"], "1L, 5B", b"a\n"),
        (
            b"\xe9\n",
            &["set fencs=utf-8", "e"],
            "[ILLEGAL BYTE in line 1] 1L, 2B",
            b"\xe9\n",
        ),
        (
            b"\xe9\n",
            &["e ++enc=utf-8 ++bad=X"],
            "[ILLEGAL BYTE in line 1] 1L, 2B",
            b"\xe9\n",
        ),
        (
            b"\xe9\n",
            &["e ++enc=utf-8 ++bad=drop", "set noro"],
            "[ILLEGAL BYTE in line 1] 1L, 1B",
            b"\n",
        ),
    ] {
        with_file("form", file, |e, dir| {
            let mut note = e.take_note();
            for command in commands {
                run(e, command).unwrap();
                let new = e.take_note();
                note = if command.starts_with('e') { new } else { note };
            }
            assert!(
                note.ends_with(&format!("doc\" {said}")),
                "{note} {commands:?}"
            );
            let result = run(e, "w");
            // Text that lacks some of the file is only read, until somebody says otherwise.
            let refused = ["\u{20ac}", "bad=X"]
                .iter()
                .any(|s| commands.concat().contains(s));
            assert_eq!(result.is_err(), refused, "{commands:?}");
            assert_eq!(fs::read(dir.join("doc")).unwrap(), written, "{commands:?}");
            // Reading all of it again makes it a file to write.
            run(e, "e!").unwrap();
            assert!(!e.readonly());
        });
    }
}

#[test]
fn a_text_has_its_format_in_every_window_and_in_its_copy() {
    with_file("mac", b"one\rtwo\r", |e, dir| {
        let path = dir.join("doc");
        let name = path.as_os_str().as_bytes();
        run(e, format!("set directory={}", dir.display())).unwrap();
        run(e, "e! ++ff=mac").unwrap();
        // A command gets the lines with such ends, and gives them back so.
        run(e, "%!cat").unwrap();
        assert_eq!(e.buffer.bytes(), b"one\ntwo\n");
        run(e, "s/$/!/").unwrap();
        e.preserve().unwrap();
        run(e, "e!").unwrap();
        e.recover(name, false).unwrap();
        assert_eq!(e.value("ff"), b"mac");
        run(e, "w!").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"one!\rtwo\r");
        let first = e.number();
        run(e, format!("set hidden | e {}/new", dir.display())).unwrap();
        // As a screen does to draw the window of the other file.
        let home = e.swap_text(first);
        assert_eq!(e.value("ff"), b"mac");
        e.swap_text(home);
        assert_eq!(e.value("ff"), b"unix");
        assert!(!e.any_modified());
    });
}

#[test]
fn every_name_is_one_word_of_a_command() {
    with_file("names", b"", |e, dir| {
        let folder = dir.display();
        let start = format!("!cat {folder}/a");
        for name in [
            "a;b", "a&b", "a`b`", "a$(b)", "a'\"b", "a<>|b", "a *?[b]", "a\\b", "a!b", "a%#b",
            "a~{b,c}", "a\tb", "a\r", "a\u{e9}",
        ] {
            let path = dir.join(name);
            fs::write(&path, name).unwrap();
            let endings = |e: &Editor, line: &str| e.endings(line.as_bytes()).unwrap();
            let (at, found) = endings(e, &start);
            assert_eq!((at, found.len()), (5, 1), "{name}");
            let shell = [b"r !cat ", &found[0].text[..]].concat();
            run(e, shell).unwrap();
            assert_eq!(e.buffer.line(e.buffer.dot), Some(name.as_bytes()));
            let (_, found) = endings(e, &format!("e {folder}/a"));
            let line = [&found[0].text[..], b" "].concat();
            let read = e.filename(commands::trimmed(&line)).unwrap();
            assert_eq!(read, path.as_os_str().as_bytes());
            fs::remove_file(&path).unwrap();
        }
        // The shell would run what comes after the newline.
        fs::write(dir.join("a\nb"), "").unwrap();
        assert_eq!(e.endings(start.as_bytes()).unwrap().1, []);
    });
    for name in [
        "+q", ">>a", "!a", "~/a", " a ", "a\n", "a\r", "a\x0c", "$HOME", "#", "-",
    ] {
        let escaped = Editor::escaped(name.as_bytes());
        let e = Editor::new(Options {
            ex: true,
            ..Default::default()
        });
        assert!(!b"+>!".contains(&escaped[0]), "{name}");
        let read = e.filename(commands::trimmed(&escaped));
        assert_eq!(read, Ok(name.as_bytes().to_vec()));
    }
}

#[test]
fn undo_keeps_as_many_changes_as_undolevels_says() {
    // Each digit is a change that adds it to the line, u and r undo and redo, a number in
    // brackets goes to that state, and - goes back in time. All measured in Vim.
    const RUNS: &[(&str, &str, &str)] = &[
        ("2", "1234uuuu", ".1"),
        ("2", "1234[0]", ".1"),
        ("2", "1234[2]", ".12"),
        ("0", "12u", ".1"),
        ("0", "12uu", ".12"),
        ("0", "12ur", ".1"),
        // A state on another branch is as far as with any other value.
        ("1000", "1u23=0[1]", ".1"),
        ("1000", "1u23=0[0]", "."),
        ("1000", "1u23=0[1][3]", ".23"),
        ("-1", "12uu", ".12"),
        // The other branch from the start goes first, and as a whole.
        ("3", "123uu4uuuu", "."),
        ("3", "123uu45--", ".123"),
        ("2", "1u2u3---", "."),
    ];
    for (levels, keys, text) in RUNS {
        let mut e = Editor::new(Options {
            ex: true,
            ..Options::default()
        });
        e.ask = true;
        e.load(b"doc", b".\n", Default::default());
        let mut run = |command: &str| {
            let _ = e.command(command.as_bytes(), &mut io::empty(), &mut io::sink());
        };
        run(&format!("set undolevels={levels}"));
        let mut rest = keys.chars();
        while let Some(key) = rest.next() {
            match key {
                'u' => run("undo"),
                'r' => run("redo"),
                '=' => run(&format!("set undolevels={}", rest.next().unwrap())),
                '-' => run("earlier 1"),
                '[' => run(&format!(
                    "undo {}",
                    rest.by_ref().take_while(|&c| c != ']').collect::<String>()
                )),
                _ => run(&format!("s/$/{key}/")),
            }
        }
        let now = String::from_utf8(e.buffer.bytes()).unwrap();
        assert_eq!(now.trim_end(), *text, "undolevels={levels} {keys}");
    }
}

/// Gives the answers of a list, one after the other, and keeps the questions.
struct Script {
    answers: std::cell::RefCell<Vec<u8>>,
    asked: std::cell::RefCell<Vec<u8>>,
}

impl Asks for Script {
    fn agree(&self, _: &[u8], question: &str) -> (bool, String) {
        self.asked.borrow_mut().extend(question.bytes());
        (self.answers.borrow_mut().remove(0) == b'y', String::new())
    }
    fn ask(&self, _: &[u8], _: &Opener) -> Answer {
        Answer::Edit
    }
    fn warn(&self, text: &[u8], keys: &str, letters: &[u8]) -> (Option<u8>, bool) {
        (self.choose(text, keys, letters), false)
    }
    fn choose(&self, question: &[u8], _: &str, letters: &[u8]) -> Option<u8> {
        self.asked.borrow_mut().extend(question);
        let answer = self.answers.borrow_mut().remove(0);
        assert!(answer == b'E' || letters.contains(&answer));
        Some(answer).filter(|answer| *answer != b'E')
    }
}

#[test]
fn a_question_decides_what_happens_to_unsaved_text() {
    // Measured in Vim: a command, the answers with E for Escape, what is asked about, the file
    // that has the cursor or - after the editor has ended, and what the files a and b hold.
    const RUNS: &[(&str, &str, &str, &str, &str)] = &[
        ("e @/b", "y", "a", "b", "Xa b"),
        ("e @/b", "n", "a", "b", "a b"),
        ("e @/b", "E", "a", "a", "a b"),
        ("qa", "y", "a", "-", "Xa b"),
        ("qa", "n", "a", "-", "a b"),
        ("qa", "E", "a", "a", "a b"),
        ("w @/b", "y", "b", "a", "a Xa"),
        ("w @/b", "n", "b", "a", "a b"),
        ("hide e @/b | s/^/X/ | qa", "yy", "ba", "-", "Xa Xb"),
        ("hide e @/b | s/^/X/ | qa", "nn", "ba", "-", "a b"),
        ("hide e @/b | s/^/X/ | qa", "nE", "ba", "a", "a b"),
        ("hide e @/b | s/^/X/ | qa", "a", "b", "-", "Xa Xb"),
        ("hide e @/b | s/^/X/ | qa", "d", "b", "-", "a b"),
        // Save All leaves out a file whose changes were not wanted.
        (
            "hide e @/b | s/^/X/ | hide e @/c | s/^/X/ | qa",
            "na",
            "ca",
            "-",
            "Xa Xb c",
        ),
    ];
    for (command, answers, asked, at, texts) in RUNS {
        with_file("questions", b"", |e, dir| {
            for name in ["a", "b", "c"] {
                fs::write(dir.join(name), format!("{name}\n")).unwrap();
            }
            let script = std::rc::Rc::new(Script {
                answers: std::cell::RefCell::new(answers.as_bytes().to_vec()),
                asked: Default::default(),
            });
            e.asker = Some(script.clone());
            e.ask = true;
            let folder = dir.to_str().unwrap();
            for line in ["set confirm", "e @/a", "s/^/X/", command] {
                let _ = run(e, line.replace('@', folder));
            }
            let questions = script.asked.borrow();
            let questions = String::from_utf8_lossy(&questions);
            let names: String = questions
                .split(&format!("{folder}/"))
                .skip(1)
                .filter_map(|rest| rest.chars().next())
                .collect();
            let name = match e.quit {
                true => "-".to_owned(),
                false => String::from_utf8_lossy(&e.name[folder.len() + 1..]).into_owned(),
            };
            let read = |name| fs::read_to_string(dir.join(name)).unwrap();
            let mut held = format!("{} {}", read("a").trim_end(), read("b").trim_end());
            if command.contains("@/c") {
                held += &format!(" {}", read("c").trim_end());
            }
            assert_eq!(
                (&names[..], &name[..], &held[..]),
                (*asked, *at, *texts),
                "{command} {answers}"
            );
        });
    }
}

/// The answers are about the texts as they are then. What a command of an event changes after
/// that is asked about again.
#[test]
fn a_question_comes_again_for_a_text_that_an_event_changes() {
    // A command, the texts whose write changes one, the answers, and what is saved at the end or
    // - if vi goes on. The text a is the one that is edited, and b is hidden.
    for (command, writes, answers, ends) in [
        ("confirm qa", ("a", "a"), "yc", false),
        ("confirm qa", ("a", "a"), "ynn", true),
        ("confirm qa", ("a", "a"), "ac", false),
        ("confirm qa", ("a", "b"), "yy", true),
        ("confirm qa", ("a", "b"), "yc", false),
        ("confirm qa", ("b", "a"), "ac", false),
        ("confirm qa", ("b", "a"), "ay", true),
        // A no was for the text as it was then.
        ("confirm qa", ("b", "a"), "nyc", false),
        ("confirm qa", ("b", "a"), "nyy", true),
        ("confirm q", ("a", "a"), "y", false),
        ("confirm e c", ("a", "a"), "y", false),
        ("confirm wqa", ("b", "a"), "c", false),
        ("wqa!", ("b", "a"), "", false),
        ("set awa | qa", ("b", "a"), "", false),
        ("wqa", ("a", "b"), "", true),
    ] {
        with_file("asks-again", b"", |e, dir| {
            for name in ["a", "b", "c"] {
                fs::write(dir.join(name), name).unwrap();
            }
            let script = std::rc::Rc::new(Script {
                answers: std::cell::RefCell::new(answers.as_bytes().to_vec()),
                asked: Default::default(),
            });
            e.asker = Some(script.clone());
            e.ask = true;
            let at = dir.display();
            for line in [
                "set hidden",
                "e @/a",
                "s/^/more /",
                "e @/b",
                "s/^/more /",
                "e @/a",
            ] {
                run(e, line.replace('@', dir.to_str().unwrap())).unwrap();
            }
            run(e, "set nohidden").unwrap();
            let (event, changed) = writes;
            let late = format!("call setbufline('{at}/{changed}', 1, 'late')");
            run(e, format!("au BufWritePost {event} {late}")).unwrap();
            let result = run(e, command.replace("e c", &format!("e {at}/c")));
            let asked = String::from_utf8_lossy(&script.asked.borrow()).into_owned();
            let what = format!("{command} {writes:?} {answers}: {asked} {result:?}");
            assert_eq!(e.done(), ends, "{what}");
            assert!(script.answers.borrow().is_empty(), "{what}");
            let held = printed(e, &format!("echo getbufline('{at}/{changed}', 1)"));
            let saved = fs::read(dir.join(changed)).unwrap() == b"late\n";
            assert!(saved || held == "['late']\n", "{what}: {held}");
        });
    }
}

/// Only a copy that has the changes, and that -r finds, is one.
#[test]
fn a_panic_names_the_texts_that_have_no_copy() {
    with_file("panic", b"one\n", |e, dir| {
        run(e, format!("set hidden directory={}", dir.display())).unwrap();
        for name in ["kept", "gone", "bare"] {
            run(e, format!("e {}/{name}", dir.display())).unwrap();
            run(e, format!("call setline(1, '{name}')")).unwrap();
            if name == "bare" {
                run(e, "setlocal noswapfile").unwrap();
            }
            e.keep_copy(1);
        }
        for copy in copies(e, dir.join("gone").as_os_str().as_bytes()) {
            fs::remove_file(copy.path).unwrap();
        }
        let named = |name: &str| dir.join(name).as_os_str().as_bytes().to_vec();
        let mut said = super::save_at_panic();
        said.sort();
        let (all, nothing) = (super::Copied::All, super::Copied::Nothing);
        let want = [("bare", nothing), ("gone", nothing), ("kept", all)];
        assert_eq!(said, want.map(|(name, copied)| (named(name), copied)));
        // What was saved since then is no loss.
        run(e, "w").unwrap();
        e.keep_copy(1);
        assert_eq!(super::save_at_panic(), []);
    });
}

#[test]
fn a_backup_is_a_file_of_its_own() {
    with_file("backup", b"old\n", |e, dir| {
        fs::write(dir.join("other"), "other\n").unwrap();
        fs::create_dir(dir.join("held")).unwrap();
        // The copy takes the place of a link and leaves the file that it leads to.
        std::os::unix::fs::symlink(dir.join("other"), dir.join("doc~")).unwrap();
        run(e, "set backup backupskip=").unwrap();
        run(e, "s/old/new/").unwrap();
        run(e, "w").unwrap();
        let read = |name: &str| {
            fs::read_to_string(dir.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
        };
        assert_eq!(
            (&read("doc~")[..], &read("other")[..]),
            ("old\n", "other\n")
        );
        let held = dir.join("held").display().to_string();
        run(e, format!("set backupdir={held}// backupext=.old")).unwrap();
        run(e, "w").unwrap();
        let name = dir.join("doc").display().to_string().replace('/', "%");
        assert_eq!(read(&format!("held/{name}.old")), "new\n");
        // Without a backup nothing is written.
        run(e, "s/new/newer/").unwrap();
        run(e, format!("set backupdir={}", dir.join("none").display())).unwrap();
        assert_eq!(run(e, "w"), Err(confirm::NO_BACKUP));
        assert_eq!(read("doc"), "new\n");
        run(e, "set backupskip=doc").unwrap();
        run(e, "w").unwrap();
        assert_eq!(read("doc"), "newer\n");
        // Nobody becomes the owner by running the copy.
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.join("doc"), fs::Permissions::from_mode(0o6750)).unwrap();
        run(e, "set backupskip= backupdir=. backupext=~").unwrap();
        run(e, "w").unwrap();
        let mode = fs::metadata(dir.join("doc~")).unwrap().permissions().mode();
        assert_eq!(mode & 0o7777, 0o750);
    });
}

#[test]
fn a_command_gives_back_what_it_leaves_alone_in_every_encoding() {
    with_file("filtered", b"caf\xe9\n", |e, dir| {
        let path = dir.join("doc");
        for (list, file) in [
            ("latin1", &b"caf\xe9\n"[..]),
            ("ucs-bom,utf-8,latin1", b"caf\xe9\n"),
            ("utf-16le,utf-8", b"c\0\xe9\0\n\0"),
            ("latin1", b"\xc3\xa9\n"),
        ] {
            fs::write(&path, file).unwrap();
            run(e, format!("set fencs={list}")).unwrap();
            run(e, "e!").unwrap();
            run(e, "%!cat").unwrap();
            run(e, "w").unwrap();
            assert_eq!(fs::read(&path).unwrap(), file, "{list}");
        }
        // What is no UTF-8 is still converted.
        run(e, "r !printf 'x\\351\\n'").unwrap();
        assert_eq!(e.buffer.line(2), Some("x\u{e9}".as_bytes()));
        // A line can start with the character that is a mark at the start of a file.
        let file = "a\n\u{feff}b\n\u{feff}c\n".as_bytes();
        fs::write(&path, file).unwrap();
        for command in ["set fencs=utf-8", "e!", "2!cat", "2,$!cat", "w"] {
            run(e, command).unwrap();
        }
        assert_eq!(fs::read(&path).unwrap(), file);
    });
}

#[test]
fn a_file_is_read_by_its_own_options() {
    let wide = b"\xff\xfeh\0\n\0";
    for before in ["e ++bin @/data", "e @/data | setl bin", "enew | setl bin"] {
        with_file("own-options", b"x\n", |e, dir| {
            let folder = dir.display().to_string();
            fs::write(dir.join("data"), "data\n").unwrap();
            fs::write(dir.join("wide"), wide).unwrap();
            run(e, before.replace('@', &folder)).unwrap();
            run(e, format!("e {folder}/wide")).unwrap();
            assert_eq!(e.buffer.bytes(), b"h\n", "{before}");
            assert!(!e.flag("binary"));
            run(e, "w").unwrap();
            assert_eq!(fs::read(dir.join("wide")).unwrap(), wide);
            // Measured: the mark of a file does not go into the middle of another one.
            run(e, format!("w >> {folder}/data")).unwrap();
            assert_eq!(fs::read(dir.join("data")).unwrap(), b"data\nh\0\n\0");
        });
    }
}

/// Measured in ex without a screen, where another u undoes the undo.
#[test]
fn u_turns_around_without_undolevels() {
    with_file("turns", b"a\n", |e, _| {
        run(e, "set undolevels=0").unwrap();
        run(e, "s/a/b/").unwrap();
        for text in [&b"a\n"[..], b"b\n", b"a\n", b"b\n"] {
            run(e, "u").unwrap();
            assert_eq!(e.buffer.bytes(), text);
        }
        run(e, "u").unwrap();
        let _ = run(e, "redo");
        assert_eq!(e.buffer.bytes(), b"a\n");
    });
}

#[test]
fn find_looks_below_folders_as_deep_as_the_path_says() {
    with_file("deep", b"", |e, dir| {
        fs::create_dir_all(dir.join("one/two/three")).unwrap();
        for name in ["top", "one/first", "one/two/second", "one/two/three/third"] {
            fs::write(dir.join(name), "").unwrap();
        }
        // A link to a folder above must not make the search endless.
        std::os::unix::fs::symlink(dir, dir.join("one/again")).unwrap();
        for (path, name, found) in [
            ("@/**", "third", true),
            ("@/**", "top", true),
            ("@/**2", "second", true),
            ("@/**2", "third", false),
            ("@/*", "first", true),
            ("@/*", "second", false),
            ("@/one/**", "third", true),
        ] {
            run(
                e,
                format!("set path={}", path.replace('@', dir.to_str().unwrap())),
            )
            .unwrap();
            assert_eq!(
                run(e, format!("find {name}")).is_ok(),
                found,
                "{path} {name}"
            );
        }
    });
}

#[test]
fn a_mapping_of_one_file_hides_the_one_for_all() {
    with_file("own-maps", b"", |e, _| {
        run(e, "nmap x P").unwrap();
        run(e, "nmap <buffer> x dd").unwrap();
        assert_eq!(
            printed(e, "nmap x"),
            "n  x            @dd\nn  x             P\n"
        );
        for (line, error) in [
            ("nmap <unique> x yy", maps::KNOWN_KEYS),
            ("nmap <buffer> <unique> x yy", maps::KNOWN_KEYS),
        ] {
            assert_eq!(run(e, line), Err(error), "{line}");
        }
        run(e, "nunmap <buffer> x").unwrap();
        assert_eq!(
            run(e, "nmap <buffer> <unique> x yy"),
            Err(maps::GLOBAL_KEYS)
        );
        assert_eq!(printed(e, "nmap <buffer>"), "No mapping found\n");
        assert_eq!(printed(e, "nmap x"), "n  x             P\n");
    });
}

#[test]
fn an_option_that_is_not_here_is_taken_and_a_wrong_one_is_refused() {
    let mut e = Editor::new(Options {
        ex: true,
        ..Default::default()
    });
    for (line, message) in [
        ("set nosuch", "E518: Unknown option: nosuch"),
        (
            "set background=gray",
            "E474: Invalid argument: background=gray",
        ),
        ("set nomakeprg", "E474: Invalid argument: nomakeprg"),
        ("set spell=3", "E474: Invalid argument: spell=3"),
        // It would change what the text of a file means, or who can read it.
        (
            "set encoding=latin1",
            "This option has one value here, and it cannot change: encoding=latin1",
        ),
        ("set key=x", "E519: Option not supported: key=x"),
        (
            "set shortmess=y",
            "E539: Illegal character <y>: shortmess=y",
        ),
        ("set matchpairs=ab", "E474: Invalid argument: matchpairs=ab"),
    ] {
        let error = run(&mut e, line).unwrap_err();
        let said = e.explain(error);
        assert_eq!(String::from_utf8_lossy(&said), message);
    }
    for line in [
        "set makeprg=ninja\\ -v spell spl+=de nospell invspell spell! hh=3 lpl& efm< t_xy=a",
        "set selection=exclusive winminheight=0 noemoji cpo-=C cpo+=J bh=hide enc=utf-8",
        "setlocal vartabstop=4,8 omnifunc=F",
        "let &grepprg = 'x' | let &l:spell = 1 | let &t_xy .= 'a' | let &columns = 90",
        "set nomodeline",
    ] {
        run(&mut e, line).unwrap_or_else(|error| panic!("{line}: {error}"));
    }
    let known = "exists('&spell') exists('+spell') exists('+emoji') &spell &mp &t_xy &sel";
    let known = known.replace(' ', ".' '.");
    assert_eq!(
        printed(&mut e, &format!("echo {known}")),
        "1 1 1 1 ninja -v  exclusive\n"
    );
    // Of a list what is here stays. One value that is not here leaves the option as it is.
    for (asked, stays) in [
        ("virtualedit=insert,onemore", "onemore"),
        ("virtualedit=all", ""),
        ("completeopt=menu,fuzzy,popup", "menu,popup"),
        ("wildmode=longest:lastused,lastused:full", "longest,full"),
        ("formatoptions=croqwan", "roqwcn"),
        ("belloff=esc,error", ""),
        ("foldmethod=diff", "diff"),
        ("fillchars=stl:-,vert:x", "vert:x"),
    ] {
        run(&mut e, &format!("set {asked}")).unwrap();
        let name = asked.split('=').next().unwrap();
        let now = printed(&mut e, &format!("echo &{name}"));
        assert_eq!(now.trim_end().len(), stays.len(), "{asked}: {now}");
        assert!(
            name == "formatoptions" || now.trim_end() == stays,
            "{asked}: {now}"
        );
    }
    // An event that never comes keeps its commands.
    run(&mut e, "autocmd FocusGained * let g:seen = 1").unwrap();
    run(&mut e, "doautocmd FocusGained").unwrap();
    assert_eq!(
        printed(&mut e, "echo g:seen exists('##FocusGained')"),
        "1 0\n"
    );
    assert!(run(&mut e, "autocmd NoSuchEvent * echo").is_err());
}

#[test]
fn an_option_for_all_can_have_a_value_of_one_file() {
    with_file("own", b"one\n", |e, dir| {
        let [name, other] = ["doc", "other"].map(|name| dir.join(name).display().to_string());
        let shown = |e: &mut Editor| {
            let all = "[&fp, &g:fp, &l:fp, &so, &g:so, &l:so, &ar, &l:ar]";
            printed(e, &format!("echo {all}"))
                .trim_end()
                .replace("'", "")
        };
        for (line, now) in [
            ("set formatprg=g so=1 hidden", "[g, g, , 1, 1, -1, 0, -1]"),
            ("setlocal fp=a so=3 ar", "[a, g, a, 3, 1, 3, 1, 1]"),
            ("setglobal fp=h so=2", "[a, h, a, 3, 2, 3, 1, 1]"),
            ("e OTHER", "[h, h, , 2, 2, -1, 0, -1]"),
            ("e OWN", "[a, h, a, 3, 2, 3, 1, 1]"),
            // Measured: a text for all takes its own one away, and a number changes both.
            ("set fp=k so=4 noar", "[k, k, , 4, 4, 4, 0, 0]"),
            ("setlocal fp=a so< ar<", "[a, k, a, 4, 4, -1, 0, -1]"),
            ("set fp<", "[k, k, , 4, 4, -1, 0, -1]"),
            ("setlocal fp=a | setlocal fp=", "[k, k, , 4, 4, -1, 0, -1]"),
            (
                "let &l:fp = 'b' | let &g:fp = 'c'",
                "[b, c, b, 4, 4, -1, 0, -1]",
            ),
        ] {
            let line = line.replace("OTHER", &other).replace("OWN", &name);
            run(e, &line).unwrap_or_else(|error| panic!("{line}: {error}"));
            assert_eq!(shown(e), now, "{line}");
        }
        assert_eq!(
            printed(e, "setlocal ar? so?"),
            "--autoread\n  scrolloff=-1\n"
        );
        run(e, "set tags=a,b | setlocal tags=c | set tags+=d").unwrap();
        assert_eq!(printed(e, "echo &tags"), "a,b,d\n");
    });
}

#[test]
fn backupcopy_says_whether_the_same_file_gets_the_text() {
    use bu_sys::xattr::path::{get, set};
    with_file("copied", b"old\n", |e, dir| {
        let [path, link, second] = ["doc", "link", "second"].map(|name| dir.join(name));
        let path = path.as_path();
        // The option, and whether a file, one of two hard links, and a symbolic link stay.
        for (value, stays) in [
            ("yes", [true, true, true]),
            ("auto", [false, true, true]),
            ("no", [false, false, false]),
            ("auto,breaksymlink", [false, true, false]),
            ("yes,breakhardlink", [true, false, true]),
        ] {
            run(e, &format!("set backupcopy={value}")).unwrap();
            for (at, stays) in stays.into_iter().enumerate() {
                let case = format!("{value} {at}");
                for old in [path, &link, &second] {
                    let _ = fs::remove_file(old);
                }
                fs::write(path, b"old\n").unwrap();
                fs::set_permissions(path, fs::Permissions::from_mode(0o751)).unwrap();
                // Not every file system has them.
                let marked = set(path, false, b"user.note", b"kept").is_ok();
                let asked = if at == 2 { link.as_path() } else { path };
                match at {
                    1 => fs::hard_link(path, &second).unwrap(),
                    2 => symlink(path, &link).unwrap(),
                    _ => {}
                }
                let file = fs::File::open(path).unwrap();
                run(e, &format!("e! {}", asked.display())).unwrap();
                run(e, "1s/.*/new/ | w").unwrap();
                let same = file.metadata().unwrap().ino() == fs::metadata(asked).unwrap().ino();
                assert_eq!(same, stays, "{case}");
                assert_eq!(asked.is_symlink(), at == 2 && stays, "{case}");
                assert_eq!(fs::read(asked).unwrap(), b"new\n", "{case}");
                assert_eq!(fs::metadata(asked).unwrap().mode() & 0o777, 0o751, "{case}");
                let mut note = [0; 9];
                let kept = get(asked, false, b"user.note", &mut note).is_ok_and(|n| n == 4);
                assert_eq!(kept, marked, "{case}");
            }
        }
    });
}

#[test]
fn a_script_takes_the_newline_from_the_output_of_a_command() {
    with_file("newline", b"", |e, _| {
        for (text, expected) in [
            (r"substitute(system('echo hi'), '\n$', '', '')", "hi\n"),
            (
                r"substitute(system('echo a; echo b'), '\n', '-', 'g')",
                "a-b-\n",
            ),
            (
                r"string(split(system('echo a; echo b'), '\n'))",
                "['a', 'b']\n",
            ),
        ] {
            assert_eq!(printed(e, &format!("echo {text}")), expected, "{text}");
        }
    });
}

/// A write that fails, or that somebody stops, leaves one whole version somewhere.
#[test]
fn the_old_text_is_in_a_copy_while_the_new_one_is_written_over_it() {
    use file::{Old, Unsaved, Way};
    with_file("over", b"old\n", |_, dir| {
        let [doc, copy, taken] = ["doc", "doc~", "taken"].map(|name| dir.join(name));
        let read = |path: &std::path::Path| fs::read_to_string(path).unwrap_or_default();
        let way = |names: &[&std::path::Path], forced| Way {
            over: Some(true),
            old: Old::Copied(names.iter().map(|name| name.to_path_buf()).collect()),
            forced,
            ..Way::default()
        };
        let good = way(&[&dir.join("none/doc~"), &copy], false);
        let written = file::replace(&doc, &good, |f| {
            assert_eq!(read(&copy), "old\n");
            f.write_all(b"new\n")
        });
        written.unwrap();
        assert_eq!((&read(&doc)[..], copy.exists()), ("new\n", false));
        // What has the name already stays.
        fs::write(&taken, "other").unwrap();
        let count = || fs::read_dir(dir).unwrap().count();
        file::replace(&doc, &way(&[&taken], false), |f| {
            assert_eq!((&read(&taken)[..], count()), ("other", 3));
            f.write_all(b"newer\n")
        })
        .unwrap();
        assert_eq!((&read(&taken)[..], count()), ("other", 2));
        // The old text comes back. If it cannot, the copy stays, and the error names it.
        let full = |f: &mut fs::File| {
            f.write_all(b"half")?;
            Err(io::ErrorKind::StorageFull.into())
        };
        let error = file::replace(&doc, &good, full).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::StorageFull);
        assert_eq!((&read(&doc)[..], count()), ("newer\n", 2));
        let lost = |f: &mut fs::File| {
            full(f).unwrap_err();
            *f = fs::File::open(&taken)?;
            Err(io::ErrorKind::StorageFull.into())
        };
        let error = file::replace(&doc, &good, lost).unwrap_err();
        assert!(matches!(Unsaved::of(&error), Some(Unsaved::Damaged(Some(at))) if *at == copy));
        assert!(error.to_string().contains(&copy.display().to_string()));
        assert_eq!(read(&copy), "newer\n");
        // Without a copy nothing is written, unless :w! says so.
        fs::write(&doc, "old\n").unwrap();
        let none = dir.join("none/doc~");
        let error = file::replace(&doc, &way(&[&none], false), |_| panic!()).unwrap_err();
        assert!(matches!(Unsaved::of(&error), Some(Unsaved::NoCopy(_))));
        file::replace(&doc, &way(&[&none], true), |f| f.write_all(b"new\n")).unwrap();
        assert_eq!(read(&doc), "new\n");
    });
}

#[test]
fn text_from_a_pipe_has_no_name_and_is_not_saved() {
    with_file("piped", b"old\n", |e, _| {
        run(e, "enew").unwrap();
        e.open_input(b"one\r\ntwo\r\n".to_vec());
        assert_eq!(e.buffer.len(), 2);
        assert!(e.current_name().is_empty() && e.buffer.modified());
        assert_eq!(run(e, "q"), Err(super::MODIFIED));
        assert_eq!(run(e, "w"), Err("No current filename"));
        assert_eq!(printed(e, "set ff?"), "  fileformat=dos\n");
        run(e, "1d").unwrap();
        run(e, "undo").unwrap();
        assert!(e.buffer.modified());
    });
}

/// Measured, but for the refusals: Vim replaces the file then.
#[test]
fn an_undo_that_brings_back_a_text_without_some_of_its_file_does_not_save_it() {
    with_file("lossy", b"a\xffb\n", |e, dir| {
        for command in ["set fencs=utf-8", "e ++bad=drop", "e! ++bad=keep"] {
            run(e, command).unwrap();
        }
        assert!(!e.readonly());
        run(e, "undo").unwrap();
        assert!(run(e, "w").is_err());
        assert_eq!(fs::read(dir.join("doc")).unwrap(), b"a\xffb\n");
        // Here this takes the undo back.
        run(e, "undo").unwrap();
        run(e, "w").unwrap();
        assert_eq!(fs::read(dir.join("doc")).unwrap(), b"a\xffb\n");
        run(e, "undo").unwrap();
        run(e, "w!").unwrap();
        assert_eq!(fs::read(dir.join("doc")).unwrap(), b"ab\n");
        assert!(!e.readonly());
    });
}

/// The lines between the first and the last one go at once, and it must not show.
#[test]
fn deleting_with_global_leaves_what_single_deletions_do() {
    let text: String = (1..=40).map(|n| format!("{n}\n")).collect();
    for (pattern, command) in [("g/[1-4]$/", "d"), ("v/7/", "delete"), ("g/./", "d")] {
        // A second command on the line keeps the deletions apart.
        let results = [command.to_owned(), format!("{command}|nohlsearch")].map(|command| {
            let mut result = Vec::new();
            with_file("global-deletions", text.as_bytes(), |e, _| {
                for (name, row) in [(b'a', 3), (b'b', 17), (b'<', 12), (b'>', 24)] {
                    e.buffer.mark(name, row, 0).unwrap();
                }
                run(e, format!("{pattern}{command}")).unwrap();
                for undo in ["", "undo", "redo"] {
                    run(e, undo).unwrap();
                    let marks = b"ab<>.[]".map(|name| e.buffer.marked(name).ok());
                    result.push((
                        e.buffer.range(1, e.buffer.len()),
                        e.buffer.dot,
                        format!("{marks:?}"),
                        printed(e, "reg 123456789"),
                    ));
                }
            });
            result
        });
        assert_eq!(results[0], results[1], "{pattern}{command}");
    }
}

/// The expected texts are Vim's.
#[test]
fn a_global_inside_another_sees_one_line() {
    for (command, expected) in [
        ("g/a/%g/1/d", "b1\na2\nb2\n"),
        ("g/a/v/1/s/a/A/", "a1\nb1\nA2\nb2\n"),
        ("g/./s/b/B/e|g/2/d", "a1\nB1\n"),
    ] {
        with_file("global-in-global", b"a1\nb1\na2\nb2\n", |e, _| {
            run(e, command).unwrap();
            assert_eq!(e.buffer.range(1, e.buffer.len()), expected.as_bytes());
        });
    }
}

fn copies(e: &Editor, name: &[u8]) -> Vec<recovery::Record> {
    let target = recovery::key(name).unwrap();
    let copies = e.records(name).filter(|copy| copy.name == target);
    copies.collect()
}
/// What -r would get now.
fn copy_of(e: &Editor, name: &[u8]) -> (journal::Kept, u64) {
    let mut copies = copies(e, name);
    let copy = copies.pop().unwrap();
    assert!(copies.is_empty());
    let meta = fs::metadata(&copy.path).unwrap();
    assert_eq!(meta.mode() & 0o777, 0o600);
    (copy.text().unwrap().0, meta.len())
}

#[test]
fn a_copy_of_a_long_file_has_only_what_is_another_and_gives_all_of_it_back() {
    let lines = |end: &str| {
        let line = "one text ".repeat(12) + end;
        line.repeat((1 << 20) / line.len() + 9)
    };
    let wide = |text: &str| text.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let forms: [(Vec<u8>, &str); 7] = [
        (lines("\n").into(), "e!"),
        (lines("\n").trim_end_matches('\n').into(), "e!"),
        (lines("\r\n").into(), "e!"),
        (lines("\r").into(), "e! ++ff=mac"),
        ([b"caf\xe9\n", lines("\n").as_bytes()].concat(), "e!"),
        (wide(&format!("\u{feff}{}", lines("\n"))), "e!"),
        (format!("\u{feff}{}", lines("\n")).into(), "e!"),
    ];
    for (file, open) in forms {
        with_file("copy", &file, |e, dir| {
            let path = dir.join("doc");
            let name = path.as_os_str().as_bytes();
            run(e, format!("set directory={}", dir.display())).unwrap();
            run(e, open).unwrap();
            let mut every = false;
            for command in [
                "s/o/0/",
                "2,5d",
                "7t1",
                "20,22m3",
                "$s/$/ end/",
                "1,900g/e/s/t/T/",
                "10,1200s/e/E/",
                "undo",
                "undo",
                "g/^/s/$/ 1/|600",
                "set ff=dos",
                "1,1000d",
                "w",
                "1s/$/ after/",
            ] {
                let _ = run(e, command);
                assert_eq!(e.keep_copy(1), None);
                if !e.buffer.modified() {
                    continue;
                }
                if e.buffer.lines.since_copy.get() != Some(&[]) {
                    // A long change right after another one waits for a rest.
                    assert_eq!(e.settle_copy(), None);
                }
                let (kept, size) = copy_of(e, name);
                assert!(!kept.changed);
                assert!(kept.text == e.buffer.bytes(), "{open} {command}");
                assert_eq!(kept.form, e.buffer.form);
                every |= command.starts_with("g/^/");
                assert!(size < 1 << 19 || every, "{size} {command}");
            }
        });
    }
}

#[test]
fn a_copy_that_a_crash_cut_or_whose_file_changed_keeps_what_it_can() {
    let file = b"a line of a long file\n".repeat(60_000);
    with_file("torn", &file, |e, dir| {
        let path = dir.join("doc");
        let name = path.as_os_str().as_bytes();
        run(e, format!("set directory={}", dir.display())).unwrap();
        run(e, "1s/^/first /").unwrap();
        e.keep_copy(1);
        let before = e.buffer.bytes();
        let (_, whole) = copy_of(e, name);
        run(e, "3s/^/third /").unwrap();
        e.keep_copy(1);
        let copy = copies(e, name).remove(0).path.clone();
        let data = fs::read(&copy).unwrap();
        for cut in whole as usize..data.len() {
            fs::write(&copy, &data[..cut]).unwrap();
            assert!(copy_of(e, name).0.text == before, "{cut}");
        }
        let mut wrong = data.clone();
        *wrong.last_mut().unwrap() ^= 1;
        fs::write(&copy, wrong).unwrap();
        assert!(copy_of(e, name).0.text == before);
        fs::write(&copy, &data).unwrap();
        assert!(copy_of(e, name).0.text == e.buffer.bytes());
        // Another program writes the file. The next key makes a copy that does not need it.
        fs::write(&path, b"other\n").unwrap();
        let (kept, _) = copy_of(e, name);
        assert!(kept.changed);
        assert_eq!(
            kept.text,
            b"first a line of a long file\nthird a line of a long file\n"
        );
        e.keep_copy(1);
        let (kept, _) = copy_of(e, name);
        assert!(!kept.changed && kept.text == e.buffer.bytes());
    });
}

#[test]
fn a_copy_goes_to_the_disk_after_so_many_keys_or_a_rest() {
    with_file("rest", b"one\n", |e, dir| {
        let path = dir.join("doc");
        let name = path.as_os_str().as_bytes();
        run(e, format!("set directory={} ut=70 uc=3", dir.display())).unwrap();
        assert_eq!(e.copy_waits(), None);
        run(e, "s/$/!/").unwrap();
        e.keep_copy(1);
        let rest = Some(std::time::Duration::from_millis(70));
        assert_eq!(e.copy_waits(), rest);
        e.settle_copy();
        assert_eq!(e.copy_waits(), None);
        for waits in [rest, rest, None, rest] {
            run(e, "s/$/!/").unwrap();
            e.keep_copy(1);
            assert_eq!(e.copy_waits(), waits);
        }
        // Without swapsync the system chooses when, and with uc=0 there is no copy.
        run(e, "set swapsync=").unwrap();
        run(e, "s/$/!/").unwrap();
        e.keep_copy(1);
        assert_eq!(e.copy_waits(), None);
        assert_eq!(copies(e, name).len(), 1);
        run(e, "set uc=0").unwrap();
        e.keep_copy(1);
        assert_eq!(copies(e, name).len(), 0);
    });
}

#[test]
fn a_copy_whose_name_says_unfinished_counts_if_all_of_it_is_there() {
    with_file("renamed", b"one\n", |e, dir| {
        let path = dir.join("doc");
        let name = path.as_os_str().as_bytes();
        run(e, format!("set directory={}", dir.display())).unwrap();
        run(e, "s/$/!/").unwrap();
        e.preserve().unwrap();
        let copy = copies(e, name).remove(0).path.clone();
        let data = fs::read(&copy).unwrap();
        // No process has this number.
        let left = dir.join(".bu-ex-2147483646-1.new");
        fs::rename(&copy, &left).unwrap();
        assert_eq!(copy_of(e, name).0.text, b"one!\n");
        assert!(left.exists());
        // One that a crash cut, and one that has its size and not its text, go away.
        let blank = [&data[..data.len() - 5], &[0; 5]].concat();
        for torn in [&data[..data.len() - 1], &blank] {
            fs::write(&left, torn).unwrap();
            assert_eq!(copies(e, name).len(), 0);
            assert!(!left.exists());
            fs::write(&left, &data).unwrap();
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&left, fs::Permissions::from_mode(0o600)).unwrap();
        }
    });
}

/// Measured with FileChangedShell, whose answers reload and edit are those of l and a.
#[test]
fn a_file_is_read_again_as_it_was_or_as_a_new_one() {
    // How the file was opened, its new bytes, the answer, and the options and the text then.
    const RUNS: &[(&str, &[u8], &str, &str, &str)] = &[
        (
            "e ++enc=latin1",
            b"\xc3\xa9x\n",
            "l",
            "latin1 unix",
            "\u{c3}\u{a9}x\n",
        ),
        (
            "e ++enc=latin1",
            b"\xc3\xa9x\n",
            "a",
            "utf-8 unix",
            "\u{e9}x\n",
        ),
        (
            "e ++ff=unix",
            b"a\r\nb\r\n",
            "l",
            "utf-8 unix",
            "a\r\nb\r\n",
        ),
        ("e ++ff=unix", b"a\r\nb\r\n", "a", "utf-8 dos", "a\nb\n"),
        ("set ff=dos", b"a\nb\n", "l", "utf-8 dos", "a\nb\n"),
        (
            "set autoread",
            b"a\r\nb\r\n",
            "",
            "utf-8 unix",
            "a\r\nb\r\n",
        ),
    ];
    for (how, data, answer, options, text) in RUNS {
        with_file("read-again", b"one\n", |e, dir| {
            e.asker = Some(std::rc::Rc::new(Script {
                answers: std::cell::RefCell::new(answer.as_bytes().to_vec()),
                asked: Default::default(),
            }));
            e.ask = true;
            run(e, "set fencs=utf-8,latin1").unwrap();
            run(e, how).unwrap();
            run(e, "set ro").unwrap();
            fs::write(dir.join("doc"), data).unwrap();
            run(e, "checktime").unwrap();
            let form = e.buffer.form;
            let now = format!("{} {}", form.encoding.name(), form.ends.name());
            assert_eq!(now, *options, "{how} {answer}");
            assert_eq!(e.buffer.bytes(), text.as_bytes(), "{how} {answer}");
            assert!(e.readonly(), "{how} {answer}");
        });
    }
}

/// With binary the text is the bytes of the file, whatever the form of the text before was and
/// whatever a command says of the form, also after the file was read again.
#[test]
fn a_binary_text_has_the_bytes_of_its_file_after_every_reload() {
    let all: Vec<u8> = (0..=255).collect();
    let files = [
        [&all[..], b"\r\n", &all, b"\r\n\x1a"].concat(),
        b"\xef\xbb\xbfa\r\nb\r\n".to_vec(),
        b"a\rb\r\x1a".to_vec(),
        b"\xe9\r\n\xff\xfe\r\n".to_vec(),
        b"\x1a".to_vec(),
    ];
    let before = [
        "set nobin",
        "set ff=dos",
        "set ff=mac",
        "set fenc=latin1",
        "set fenc=utf-16",
        "set bomb",
        "e! ++ff=dos",
        "e! ++ff=mac ++enc=latin1",
        "e! ++enc=utf-16le",
    ];
    let reloads = [
        "e!",
        "l",
        "checktime",
        "e! ++ff=dos",
        "e! ++ff=mac",
        "e! ++enc=latin1",
        "e! ++enc=utf-16",
        "e! ++bin ++ff=dos ++enc=latin1",
    ];
    for (first, how) in before.iter().flat_map(|b| reloads.map(|how| (b, how))) {
        with_file("bytes", b"one\r\ntwo\r\n", |e, dir| {
            e.asker = Some(std::rc::Rc::new(Script {
                answers: std::cell::RefCell::new(vec![b'l'; files.len()]),
                asked: Default::default(),
            }));
            e.ask = true;
            run(e, first).unwrap();
            run(e, "w!|set bin").unwrap();
            if how == "checktime" {
                run(e, "set autoread").unwrap();
            }
            for bytes in &files {
                fs::write(dir.join("doc"), bytes).unwrap();
                // With an answer the question is about the reload.
                let command = if how == "l" { "checktime" } else { how };
                run(e, command).unwrap();
                run(e, "set modified|w!").unwrap();
                let now = fs::read(dir.join("doc")).unwrap();
                assert!(now == *bytes, "{first} {how}: {now:x?}");
            }
        });
    }
}

/// Measured: also for a file that was in a list before, but not for a text that is here.
#[test]
fn noswapfile_is_about_the_files_whose_text_it_reads() {
    for (commands, copied) in [
        ("n @/doc @/b|noswapfile e @/b", false),
        ("n @/doc @/b|noswapfile n", false),
        ("noswapfile e!", false),
        ("noswapfile e @/b|e @/doc|e @/b", false),
        ("set hidden|e @/b|e @/doc|noswapfile e @/b", true),
        ("noswapfile e @/b|e @/doc", true),
        ("noswapfile badd @/b|e @/b", true),
        ("noswapfile enew", false),
    ] {
        with_file("uncopied", b"one\n", |e, dir| {
            fs::write(dir.join("b"), "two\n").unwrap();
            for command in commands.split('|') {
                run(e, command.replace('@', dir.to_str().unwrap())).unwrap();
            }
            assert_eq!(e.flag("swapfile"), copied, "{commands}");
        });
    }
}

#[test]
fn verbose_names_what_changed_an_option_and_not_what_asked_for_it() {
    with_file("origins", b"", |e, dir| {
        let file = dir.join("set");
        fs::write(&file, "set ts=4\n").unwrap();
        run(e, format!("source {}", file.display())).unwrap();
        run(e, "set ts").unwrap();
        run(e, "set ts=x").unwrap_err();
        let said = printed(e, "verbose set ts?");
        assert!(said.ends_with("/set line 1\n"), "{said}");
        run(e, "set ts=3").unwrap();
        assert_eq!(printed(e, "verbose set ts?"), "  tabstop=3\n");
    });
}

#[test]
fn a_file_of_commands_that_ends_early_is_left_all_the_same() {
    struct Full;
    impl Write for Full {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::StorageFull.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    with_file("ended", b"one\ntwo\n", |e, dir| {
        let commands = dir.join("commands");
        fs::write(&commands, "nothing\n").unwrap();
        e.ask = true;
        let line = format!("source {}", commands.display());
        let result = e.command(line.as_bytes(), &mut io::empty(), &mut Full);
        assert_eq!(result, Err(WRITE));
        // A range that is backwards asks only outside of such files.
        e.asker = Some(std::rc::Rc::new(Script {
            answers: std::cell::RefCell::new(b"y".to_vec()),
            asked: Default::default(),
        }));
        assert_eq!(run(e, "2,1d"), Ok(()));
        assert!(e.buffer.is_empty());
    });
}

#[test]
fn a_file_that_has_gone_is_told_of_once() {
    with_file("told-once", b"one\n", |e, dir| {
        let script = std::rc::Rc::new(Script {
            answers: Default::default(),
            asked: Default::default(),
        });
        e.asker = Some(script.clone());
        e.ask = true;
        fs::remove_file(dir.join("doc")).unwrap();
        // A question would end the test, because no answer is there.
        for _ in 0..3 {
            run(e, "checktime").unwrap();
        }
        assert!(script.asked.borrow().is_empty());
        assert_eq!(e.buffer.bytes(), b"one\n");
    });
}

#[test]
fn a_file_that_another_program_changes_is_written_or_read_again_as_the_answer_says() {
    // Commands with the answers, what the file and the text hold then, and the questions.
    const RUNS: &[(&str, &str, &str, &str, usize)] = &[
        ("s/^/x/|w", "y", "xone\n", "xone\n", 1),
        ("s/^/x/|w!", "n", "other\n", "xone\n", 1),
        // After a no the commands of the line go on.
        ("s/^/x/|w|s/^/y/", "n", "other\n", "yxone\n", 1),
        ("s/^/x/|wq", "n", "other\n", "xone\n", 1),
        // A no is about one write, so that the next one says why it fails.
        ("s/^/x/|update|w other", "n", "other\n", "xone\n", 1),
        ("checktime", "l", "other\n", "other\n", 1),
        ("checktime", "E", "other\n", "one\n", 1),
        ("checktime|checktime", "o", "other\n", "one\n", 1),
        ("checktime|s/^/x/|w", "oy", "xone\n", "xone\n", 2),
        ("set autoread|checktime", "", "other\n", "other\n", 0),
        (
            "set autoread|s/^/x/|checktime",
            "l",
            "other\n",
            "other\n",
            1,
        ),
        ("set writeany|s/^/x/|w", "y", "xone\n", "xone\n", 1),
    ];
    for (line, answers, file, text, questions) in RUNS {
        with_file("other", b"one\n", |e, dir| {
            let script = std::rc::Rc::new(Script {
                answers: std::cell::RefCell::new(answers.as_bytes().to_vec()),
                asked: Default::default(),
            });
            e.asker = Some(script.clone());
            e.ask = true;
            fs::write(dir.join("doc"), "other\n").unwrap();
            for command in line.split('|') {
                let _ = run(e, command);
            }
            let held = fs::read_to_string(dir.join("doc")).unwrap();
            let kept = String::from_utf8(e.buffer.bytes()).unwrap();
            let asked = script.asked.borrow();
            let asked = String::from_utf8_lossy(&asked);
            let asked = asked.matches("really").count() + asked.matches("Warning").count();
            assert_eq!(
                (&held[..], &kept[..], asked),
                (*file, *text, *questions),
                "{line}"
            );
            assert!(script.answers.borrow().is_empty(), "{line}");
            assert!(!e.done(), "{line}");
        });
    }
}

/// A command for BufLeave goes to another file, whose text nobody was asked about, or changes the
/// one that is left.
#[test]
fn text_that_an_event_leads_to_is_not_lost() {
    for leave in ["enew", "e DIR/c", "e! DIR/c", "bdelete", "e DIR/other"] {
        with_file("leaves", b"one\n", |e, dir| {
            let dir = dir.display().to_string();
            fs::write(format!("{dir}/other"), "text\n").unwrap();
            run(e, format!("e {dir}/other")).unwrap();
            run(e, "s/^/more /").unwrap();
            run(e, "hide b 1").unwrap();
            run(e, "au BufLeave doc ++once b other").unwrap();
            run(e, leave.replace("DIR", &dir)).unwrap();
            assert!(e.is_unsaved(2), "{leave}");
            run(e, "hide b 2").unwrap();
            assert_eq!(e.buffer.bytes(), b"more text\n", "{leave}");
        });
    }
    for leave in ["enew", "e DIR/c"] {
        with_file("leaves", b"one\n", |e, dir| {
            run(e, "au BufLeave doc s/one/two/").unwrap();
            run(e, leave.replace("DIR", &dir.display().to_string())).unwrap();
            assert!(e.is_unsaved(1), "{leave}");
        });
    }
}

#[test]
fn an_event_keeps_its_number_when_a_command_goes_elsewhere() {
    with_file("abuf", b"one\n", |e, dir| {
        run(e, format!("e {}/other", dir.display())).unwrap();
        run(e, "au BufEnter doc b other").unwrap();
        run(e, "au BufEnter doc let n = expand('<abuf>')").unwrap();
        run(e, "b 1").unwrap();
        assert_eq!((printed(e, "echo n"), e.number()), ("1\n".into(), 2));
    });
}

/// Measured: a file that the commands of BufLeave went to is not entered again, also where they
/// lead to no other event.
#[test]
fn a_file_that_an_event_went_to_is_entered_once() {
    for (nested, want) in [("++nested ", &b"prefixtext\n"[..]), ("", b"text\n")] {
        for hidden in [false, true] {
            with_file("once", b"one\n", |e, dir| {
                let other = format!("{}/other", dir.display());
                fs::write(&other, "text\n").unwrap();
                if hidden {
                    run(e, format!("hide e {other}")).unwrap();
                    run(e, "hide b 1").unwrap();
                }
                run(e, format!("au BufLeave doc ++once {nested}e {other}")).unwrap();
                run(e, "au BufEnter other 1s/^/prefix/").unwrap();
                run(e, format!("e {other}")).unwrap();
                assert_eq!((e.number(), e.buffer.bytes()), (2, want.to_vec()));
            });
        }
    }
}

/// Whether the commands of a file go well. Such a file has loops and functions.
pub(super) fn runs(e: &mut Editor, dir: &std::path::Path, lines: &str) {
    let script = dir.join("script");
    fs::write(&script, lines).unwrap();
    run(e, format!("source {}", script.display())).unwrap();
}

/// What a script asks for has a limit, and a wrong number is an error and no overflow.
#[test]
fn what_a_script_asks_for_has_a_limit() {
    with_file("limits", b"one\ntwo\n", |e, dir| {
        let lines = "let g:said = []\n\
            function! Ask(...)\n\
            for l:text in a:000\n\
            try\n\
            execute l:text\n\
            call add(g:said, 'none')\n\
            catch\n\
            call add(g:said, matchstr(v:exception, 'E\\d\\+'))\n\
            endtry\n\
            endfor\n\
            endfunction\n\
            let g:most = 9223372036854775807\n\
            call Ask('let g:x = repeat(\"abc\", g:most)', 'let g:x = repeat([1], g:most)')\n\
            call Ask('let g:x = range(g:most)', 'let g:x = range(-g:most, g:most)')\n\
            call Ask('let g:x = printf(\"%*d\", g:most, 1)', 'let g:x = printf(\"%.*f\", g:most, 1.0)')\n\
            call Ask('let g:x = readfile(\"/dev/zero\")')\n\
            call Ask('exe \"set stl=\" .. repeat(\"%(\", 90000)')\n";
        runs(e, dir, lines);
        assert_eq!(printed(e, "echo join(g:said)").matches('E').count(), 7);
        // One value can be in another deeper than there is room for calls.
        let deep = "function! Around(f)\n\
            let F = a:f\n\
            return {-> F()}\n\
            endfunction\n\
            let [g:F, g:l, g:d] = [{-> 1}, [], {}]\n\
            for i in range(50000)\n\
            let [g:F, g:l, g:d] = [Around(g:F), [g:l], {'d': g:d}]\n\
            endfor\n\
            unlet g:F g:l g:d\n";
        runs(e, dir, deep);
        for line in [
            "9223372036854775807,+9p",
            "2,9223372036854775807+9223372036854775807p",
            "$+9223372036854775807d",
        ] {
            assert!(run(e, line).is_err(), "{line}");
        }
        for option in [
            "scrolloff",
            "winheight",
            "scroll",
            "shiftround",
            "textwidth",
        ] {
            let _ = run(e, format!("set {option}=9223372036854775807"));
            let _ = run(e, format!("set {option}+=9223372036854775807"));
            let _ = run(e, format!("let &{option} += 9223372036854775807"));
        }
        run(e, "z").unwrap();
        assert_eq!(printed(e, "echo repeat([], 9223372036854775807)"), "[]\n");
        assert_eq!(e.buffer.bytes(), b"one\ntwo\n");
    });
}

/// A list that has itself, or another one very many times, is gone through once.
#[test]
fn shared_values_are_gone_through_once() {
    with_file("shared", b"one\n", |e, dir| {
        let lines = "let g:l = [1]\n\
            for i in range(200)\n\
            let g:l = [g:l, g:l]\n\
            endfor\n\
            let g:m = deepcopy(g:l)\n\
            lockvar! g:l\n\
            unlockvar! g:l\n\
            let g:same = g:l == g:l\n\
            let g:d = {}\n\
            let g:d.d = g:d\n\
            lockvar! g:d\n\
            call garbagecollect()\n";
        runs(
            e,
            dir,
            lines.replace("call garbagecollect()\n", "").as_str(),
        );
        assert_eq!(printed(e, "echo g:same"), "1\n");
    });
}

/// Measured: an error in a :try that is inside of what :silent! runs is caught there, and one of
/// a :silent! inside of a :try is nothing.
#[test]
fn a_try_inside_a_silent_command_catches() {
    with_file("silent", b"one\n", |e, dir| {
        let lines = "function! F()\n\
            try\n\
            silent! nosuch\n\
            let g:said = 'went on'\n\
            nosuch\n\
            catch\n\
            let g:said .= ' and caught'\n\
            endtry\n\
            endfunction\n\
            silent! call F()\n\
            autocmd BufWritePre * throw 'no'\n\
            call setline(1, 'two')\n\
            try\n\
            silent! write\n\
            catch\n\
            let g:after = &modified\n\
            endtry\n";
        runs(e, dir, lines);
        assert_eq!(printed(e, "echo g:said g:after"), "went on and caught 1\n");
        assert_eq!(fs::read(dir.join("doc")).unwrap(), b"one\n");
        assert!(run(e, "wq").is_err());
        assert!(!e.done());
    });
}

/// A person who has typed Ctrl-C while a function waits for a key.
struct Leaves(std::cell::Cell<usize>);
impl Asks for Leaves {
    fn agree(&self, _: &[u8], _: &str) -> (bool, String) {
        (false, String::new())
    }
    fn ask(&self, _: &[u8], _: &Opener) -> Answer {
        Answer::Edit
    }
    fn warn(&self, _: &[u8], _: &str, _: &[u8]) -> (Option<u8>, bool) {
        (None, false)
    }
    fn choose(&self, _: &[u8], _: &str, _: &[u8]) -> Option<u8> {
        None
    }
    fn stopped(&self) -> bool {
        self.0.set(self.0.get() + 1);
        assert!(self.0.get() < 9, "the loop goes on");
        self.0.get() > 2
    }
}

#[test]
fn a_loop_that_waits_for_a_key_ends_when_nobody_answers() {
    for ask in [
        "getchar()",
        "getchar(0)",
        "confirm('a')",
        "input('a')",
        "getcharstr()",
    ] {
        with_file("leaves-loop", b"one\n", |e, dir| {
            let asker = std::rc::Rc::new(Leaves(Default::default()));
            let asks: std::rc::Rc<dyn Asks> = asker.clone();
            (e.ask, e.asker) = (true, Some(asks));
            let script = dir.join("script");
            fs::write(&script, format!("while 1\ncall {ask}\nendwhile\n")).unwrap();
            let _ = run(e, format!("source {}", script.display()));
            assert_eq!(asker.0.get(), 3, "{ask}");
        });
    }
}

/// What an expression must not change while something waits for its value.
#[derive(PartialEq)]
struct Seen {
    text: Vec<u8>,
    revision: u64,
    done: bool,
    name: Option<Vec<u8>>,
    rest: Option<(std::path::PathBuf, [String; 3], Vec<(String, Vec<u8>)>)>,
}
/// With `drawing`, everything that is no variable is to stay.
fn seen(e: &mut Editor, dir: &std::path::Path, drawing: bool) -> Seen {
    let rest = drawing.then(|| {
        let mut files: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .map(|path| {
                (
                    path.display().to_string(),
                    fs::read(&path).unwrap_or_default(),
                )
            })
            .collect();
        files.sort();
        let here = std::env::current_dir().unwrap();
        (
            here,
            ["set all", "marks", "ls!"].map(|line| printed(e, line)),
            files,
        )
    });
    Seen {
        text: e.buffer.bytes(),
        revision: e.buffer.revision(),
        done: e.done(),
        name: e.name_of(e.number()).map(Into::into),
        rest,
    }
}
/// Each command of POSIX, of the language, and of Vim, with some arguments, and each function,
/// as expressions, with what they say that they change. % is the folder in them.
fn all_that_can_run() -> Vec<(Vec<String>, locks::Changes)> {
    let mut all = Vec::new();
    let commands = commands::table()
        .map(|(name, letter)| (name, locks::changes(letter, true)))
        .chain(more::table().map(|(name, more)| (name, Some(more.changes()))))
        .chain(script::table().map(|(name, word)| (name, Some(word.changes()))))
        .chain(maps::NAMES.map(|name| (name, Some(locks::Changes::Script))));
    let some = [
        "",
        "!",
        " %/other",
        "! %/other",
        "! %/made",
        " /o/x/",
        " /o/d",
        " a %/other",
        " a=1",
        " ts=3",
        " > %/made",
        " >> %/other",
        " $x",
        " =1",
        " set ts=3",
        " w! %/made",
        " +d %/other",
        " 1 d",
        " normal x",
        " .",
        " 0",
    ];
    for (name, changes) in commands {
        let changes = changes.unwrap_or_else(|| panic!("the command {name} has no entry"));
        let args = some
            .iter()
            .flat_map(|args| ["", "1,2"].map(|range| (range, args)));
        // The one that sleeps does so for as long as it says, and nothing else.
        let args = args.filter(|_| name != "sleep");
        let run = args.map(|(range, args)| format!("execute('{range}{name}{args}')"));
        all.push((run.collect(), changes));
    }
    let lists = [
        ["'%/other'"; 5],
        ["1"; 5],
        ["'%/made'"; 5],
        ["[1, 2, 1, 0]"; 5],
        ["'.'", "'x'", "'%/other'", "1", "1"],
        ["1", "'%/made'", "'p'", "0", "0"],
        ["'%/other'", "'%/made'", "''", "0", "0"],
        ["['a']", "'%/other'", "''", "0", "0"],
        ["'%/other'", "'&ts'", "3", "0", "0"],
        ["1", "'&ts'", "3", "0", "0"],
        ["1", "1", "'&ts'", "3", "0"],
        ["\"'a\"", "[0, 2, 1, 0]", "0", "0", "0"],
        ["\"'<\"", "[0, 2, 1, 0]", "0", "0", "0"],
        ["{'a': 1}", "{-> setline(1, 'x')}", "0", "0", "0"],
        ["[1, 2]", "'execute(\"d\")'", "0", "0", "0"],
        ["{-> execute('w! %/made')}", "[]", "{}", "0", "0"],
        ["\"dd\"", "'x'", "0", "0", "0"],
    ];
    for &(name, least, most, _, changes, _) in known::table() {
        let counts = |list| (least..=most.min(5)).map(move |count| (list, count));
        let calls = lists.iter().flat_map(counts);
        let run = calls.map(|(list, count)| format!("{name}({})", list[..count].join(", ")));
        all.push((run.collect(), changes));
    }
    all
}
/// A new command or a new function cannot be forgotten: each letter has an entry, the other
/// tables do not compile without one, and none does more than its entry says.
#[test]
fn nothing_changes_what_is_locked() {
    with_file("locked", b"one\ntwo\nthree\n", |e, dir| {
        fs::write(dir.join("other"), "d\n").unwrap();
        for line in ["1s/one/0/", "2ka", "set hidden", "set shell=/bin/false"] {
            run(e, line).unwrap();
        }
        let all = all_that_can_run();
        for lock in [Lock::Drawing, Lock::Keys, Lock::Text] {
            let drawing = lock == Lock::Drawing;
            let before = seen(e, dir, drawing);
            for (expressions, changes) in &all {
                use locks::Changes::*;
                if !drawing && matches!(changes, Files | Options | Marks | Keyboard | Outside) {
                    // Only what a drawing expression runs cannot do these.
                    assert_eq!(e.locked(lock, |e| e.may(*changes)), Ok(()));
                    continue;
                }
                for expression in expressions {
                    let line = expression.replace('%', &dir.display().to_string());
                    if drawing {
                        let value = value::Value::Text(line.into_bytes());
                        e.set_variable(b"g:line", value).unwrap();
                        run(e, "set statusline=%{eval(g:line)}").unwrap();
                        let _ = e.format_now("statusline");
                        run(e, "set statusline=").unwrap();
                    } else {
                        let mut out = Vec::new();
                        let _ = e.locked(lock, |e| e.whole_value(line.as_bytes(), &mut out));
                    }
                }
                let after = seen(e, dir, drawing);
                assert!(after == before, "{expressions:?} under {lock:?}");
            }
        }
    });
}

/// Vim lets such a list grow, and then its loop may never end.
#[test]
fn a_slice_makes_no_list_longer_while_a_function_runs_for_its_items() {
    with_file("grows", b"one\n", |e, dir| {
        let lines = "let g:out = []\n\
            for g:way in ['map', 'filter', 'foreach', 'reduce']\n\
            let g:l = [1, 2]\n\
            let g:n = 0\n\
            function! Grow(...)\n\
            let g:n += 1\n\
            let g:l[1:] = [3, 4, 5]\n\
            endfunction\n\
            try\n\
            execute 'call' g:way . '(g:l, function(\"Grow\"))'\n\
            catch\n\
            call add(g:out, g:way . matchstr(v:exception, 'E\\d\\+') . g:n . len(g:l))\n\
            endtry\n\
            endfor\n\
            let g:l[1:] = [3, 4, 5]\n";
        runs(e, dir, lines);
        assert_eq!(
            printed(e, "echo join(g:out) len(g:l)"),
            "mapE74112 filterE74112 foreachE74112 reduceE74212 4\n"
        );
    });
}

#[test]
fn a_pattern_of_an_event_matches_all_that_its_braces_stand_for() {
    with_file("braces", b"one\n", |e, _| {
        run(e, "let g:n = 0").unwrap();
        // These are a million million names.
        let many = "{a,b}".repeat(40);
        run(e, format!("autocmd User {many}c let g:n += 1")).unwrap();
        run(e, format!("silent! doautocmd User {}c", "ab".repeat(20))).unwrap();
        run(e, format!("silent! doautocmd User {}c", "ab".repeat(19))).unwrap();
        run(e, format!("silent! doautocmd User {}", "ab".repeat(20))).unwrap();
        assert_eq!(printed(e, "echo g:n"), "1\n");
        assert!(run(e, "autocmd User {a,b let g:n += 1").is_err());
        assert!(run(e, "autocmd User a,b} let g:n += 1").is_err());
    });
}

#[test]
fn a_file_is_found_by_a_pattern_of_its_name() {
    let mut editor = Editor::new(Options {
        ex: true,
        ..Options::default()
    });
    let names: [&[u8]; 4] = [b"b.txt", b"ab.txt", b"[Plugins]", b"__List__"];
    for name in names {
        editor.expect(name, None);
    }
    let found = |pattern: &[u8]| {
        let numbers = editor.listed();
        let number = editor.named_like(pattern, &numbers).ok().flatten();
        number.and_then(|number| Some(editor.name_of(number)?.to_vec()))
    };
    let known: [(&[u8], &[u8]); 7] = [
        (b"^b.txt$", b"b.txt"),
        (b"ab*", b"ab.txt"),
        (b"b", b"b.txt"),
        (b"^\\[Plugins]$", b"[Plugins]"),
        (b"List", b"__List__"),
        (b"^__List__$", b"__List__"),
        (b"?b.t{x,y}t", b"ab.txt"),
    ];
    for (pattern, name) in known {
        assert_eq!(found(pattern).as_deref(), Some(name));
    }
    for pattern in [&b"^List$"[..], b"*.txt", b"^", b"$", b"\\", b"[", b"{", b""] {
        found(pattern);
    }
    assert_eq!(found(b"^List$"), None);
    assert_eq!(found(b"txt$"), None);
}

/// One with `abort` ends where one that it calls gave up. Without that, this took 4^100 calls.
#[test]
fn a_function_ends_with_the_one_that_it_called() {
    // A hundred calls in each other are too much for the stack of a test's thread without
    // optimization. This much the first thread of a program has.
    let calls = std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(functions_end_together);
    assert!(calls.is_ok_and(|calls| calls.join().is_ok()));
}

fn functions_end_together() {
    with_file("aborted", b"one\n", |e, dir| {
        let script = dir.join("script");
        let lines = "let [g:n, g:s] = [0, '']\n\
            function! Again() abort\n\
            let g:n += 1\n\
            call Again()\n\
            call Again()\n\
            call Again()\n\
            call Again()\n\
            endfunction\n\
            call Again()\n\
            function! Gives() abort\n\
            call Nope()\n\
            let g:s .= 'a'\n\
            endfunction\n\
            function! Takes() abort\n\
            silent! call Gives()\n\
            let g:s .= 'b'\n\
            call Gives()\n\
            let g:s .= 'c'\n\
            endfunction\n\
            call Takes()\n\
            let g:s .= 'd'\n";
        fs::write(&script, lines).unwrap();
        let _ = run(e, format!("source {}", script.display()));
        assert_eq!(printed(e, "echo g:n g:s"), "100 abd\n");
    });
}
