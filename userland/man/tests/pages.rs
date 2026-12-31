//! What the captured cases cannot show, and pages that stand for another page.
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

const MDOC: &str = ".Dd December 1, 2026\n.Dt LS 1\n.Os\n.Sh NAME\n.Nm ls\n.Nd list files\n";
const MAN: &str = ".TH LS 1\n.SH NAME\nls \\- list files\n";

/// A manual hierarchy that is removed afterward.
struct Tree(PathBuf);

impl Tree {
    fn new(name: &str, pages: &[(&str, &str)]) -> Tree {
        let root = env::temp_dir().join(format!("man-{name}-{}", std::process::id()));
        for (file, text) in pages {
            let file = root.join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }
        Tree(root)
    }

    fn man(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_man"))
            .args(args)
            .env("MANPATH", &self.0)
            .output()
            .unwrap()
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn each_page_counts_in_the_status() {
    let tree = Tree::new(
        "status",
        &[
            ("man1/ls.1", MDOC),
            ("man8/ls.8", MAN),
            ("man1/empty.1", ""),
        ],
    );
    let out = tree.man(&["-a", "ls"]);
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(text.matches("list files").count(), 2, "{text}");
    // A missing page does not hide a failure, in either order.
    for (names, status) in [
        (["ls", "nope"], 16),
        (["empty", "nope"], 3),
        (["nope", "empty"], 3),
    ] {
        assert_eq!(tree.man(&names).status.code(), Some(status), "{names:?}");
    }
}

/// The reference prints a page's whole path, so the suite cannot compare it.
#[test]
fn paths_are_absolute() {
    let tree = Tree::new("where", &[("man1/ls.1", MAN), ("man8/ls.8", MAN)]);
    let file = |name: &str| format!("{}\n", tree.0.join(name).display());
    let out = tree.man(&["-w", "-a", "ls"]);
    let expected = file("man1/ls.1") + &file("man8/ls.8");
    assert_eq!(String::from_utf8(out.stdout).unwrap(), expected);
    let out = Command::new(env!("CARGO_BIN_EXE_man"))
        .args(["-M", ".", "-w", "8", "ls"])
        .current_dir(&tree.0)
        .output()
        .unwrap();
    let shown = PathBuf::from(String::from_utf8(out.stdout).unwrap().trim_end());
    assert!(shown.is_absolute(), "{shown:?}");
    assert_eq!(
        shown.canonicalize().unwrap(),
        tree.0.join("man8/ls.8").canonicalize().unwrap()
    );
}

#[test]
fn control_characters_stay_out_of_the_text() {
    let page = ".TH X 1\n.SH NAME\nx \\- a\u{1b}]0;title\u{7}b\u{9b}31m\n";
    let tree = Tree::new("control", &[("man1/x.1", page)]);
    let out = tree.man(&["x"]);
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        !text.contains(|c: char| c.is_control() && c != '\n'),
        "{text:?}"
    );
}

#[test]
fn a_page_shows_the_page_it_names() {
    let tree = Tree::new(
        "so",
        &[("man1/ls.1", MAN), ("man1/dir.1", ".so man1/ls.1\n")],
    );
    let (ls, dir) = (tree.man(&["ls"]), tree.man(&["dir"]));
    assert!(String::from_utf8_lossy(&ls.stdout).contains("list files"));
    assert_eq!(dir.stdout, ls.stdout);
    assert_eq!(dir.status.code(), Some(0));
    assert!(dir.stderr.is_empty());
}

/// A page from before UTF-8 is in the set that its language had, and not in Latin-1.
#[test]
fn an_old_page_is_in_the_set_of_its_language() {
    let tree = Tree::new("old", &[]);
    for (folder, word, text) in [
        ("ja", "日本語", &b"\xc6\xfc\xcb\xdc\xb8\xec"[..]),
        ("ko", "한국어", b"\xc7\xd1\xb1\xb9\xbe\xee"),
        ("zh_CN", "中文", b"\xd6\xd0\xce\xc4"),
        ("zh_TW", "中文", b"\xa4\xa4\xa4\xe5"),
        ("pl", "jaźń", b"ja\xbc\xf1"),
        ("ru", "Имя", b"\xe9\xcd\xd1"),
        ("ru_RU.CP1251", "Имя", b"\xc8\xec\xff"),
        ("de", "Größe", b"Gr\xf6\xdfe"),
        ("vi", "tiếng Việt", b"ti\xd5ng Vi\xd6t"),
    ] {
        let page = [b".TH X 1\n.SH NAME\nx \\- ", text, b"\n"].concat();
        let file = tree.0.join(folder).join("man1/x.1");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, page).unwrap();
        let file = file.to_str().unwrap();
        let source = tree.man(&["-R", "UTF-8", file]);
        assert_eq!(
            String::from_utf8(source.stdout).unwrap(),
            format!(".TH X 1\n.SH NAME\nx \\- {word}\n")
        );
        let shown = tree.man(&["-E", "UTF-8", file]);
        let shown = String::from_utf8(shown.stdout).unwrap();
        assert!(
            shown.contains(&format!("x - {word}\n")),
            "{folder}: {shown}"
        );
    }
    // The language of the folder counts, and not that of the reader.
    let german = tree.0.join("de/man1/x.1");
    let source = tree.man(&["-L", "ru", "-R", "UTF-8", german.to_str().unwrap()]);
    assert!(String::from_utf8(source.stdout).unwrap().contains("Größe"));
}

#[test]
fn a_page_without_text_is_a_failure() {
    let tree = Tree::new(
        "blank",
        &[
            ("man1/empty.1", ""),
            ("man1/gone.1", ". so man1/missing.1\n"),
            (
                "man1/deep.1",
                ".TH DEEP 1\n.SH NAME\ndeep\n.so man1/deep.1\n",
            ),
            ("man1/ls.1", MAN),
        ],
    );
    for (page, reason) in [
        ("empty", "this page has no text to show"),
        ("gone", "this page has no text to show"),
        ("deep", "too many nested .so requests"),
    ] {
        // The pages after it still appear.
        let out = tree.man(&[page, "ls"]);
        assert_eq!(out.status.code(), Some(3), "{page}");
        assert!(String::from_utf8_lossy(&out.stdout).contains("list files"));
        let err = String::from_utf8(out.stderr).unwrap();
        let file = tree.0.join(format!("man1/{page}.1"));
        assert!(
            err.ends_with(&format!("man: {}: {reason}\n", file.display())),
            "{err}"
        );
    }
}

#[test]
fn a_page_can_come_from_a_pipe() {
    let tree = Tree::new("pipe", &[("man1/ls.1", MAN)]);
    let pipe = tree.0.join("page");
    let made = Command::new("mkfifo").arg(&pipe).status().unwrap();
    assert!(made.success());
    let man = Command::new(env!("CARGO_BIN_EXE_man"))
        .arg("-l")
        .arg(&pipe)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // One writer: a second read of the pipe would wait forever.
    fs::write(&pipe, MAN).unwrap();
    let out = man.wait_with_output().unwrap();
    assert!(String::from_utf8(out.stdout)
        .unwrap()
        .contains("list files"));
    assert!(out.status.success());
}

#[test]
fn a_page_cannot_take_all_of_the_memory() {
    let large = vec![b'a'; 70 << 20];
    let packed = |data: &[u8]| {
        let mut packed = Vec::new();
        bu_flate::encode(
            &mut &data[..],
            &mut packed,
            bu_flate::Format::Gzip,
            1,
            None,
            0,
        )
        .unwrap();
        packed
    };
    let twice = ".TH A 1\n.SH NAME\na \\- b\n.so man1/half.1\n.so man1/half.1\n";
    let wide = ".TH A 1\n.SH NAME\na \\- b\\h'99999999n'c\n.br\n\
                d\\l'99999999n'\n.br\ne\\L'99999999v'\n";
    let tree = Tree::new("large", &[("man1/twice.1", twice), ("man1/wide.1", wide)]);
    fs::write(tree.0.join("man1/bomb.1.gz"), packed(&large)).unwrap();
    let half = packed(&large[..40 << 20]);
    fs::write(tree.0.join("man1/half.1.gz"), half).unwrap();
    // Its own text behind the request counts too.
    let behind = [&b".TH A 1\n.so man1/half.1\n"[..], &large[..30 << 20]].concat();
    fs::write(tree.0.join("man1/behind.1"), behind).unwrap();
    for (page, status, reason) in [
        ("bomb", 2, ".1.gz: The text is over 64 MiB\n"),
        ("twice", 3, ".1: its .so requests make a page over 64 MiB\n"),
        (
            "behind",
            3,
            ".1: its .so requests make a page over 64 MiB\n",
        ),
    ] {
        let out = tree.man(&[page]);
        assert_eq!(out.status.code(), Some(status), "{page}");
        assert!(out.stdout.is_empty());
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(err.ends_with(&format!("{page}{reason}")), "{err}");
    }
    let out = tree.man(&["wide"]);
    assert_eq!(out.status.code(), Some(0));
    // The two lines across have at most 32,767 characters, and the line down as many rows.
    let text = String::from_utf8(out.stdout).unwrap();
    let across = text.lines().map(|l| l.chars().count()).max();
    assert!(across <= Some(32_767), "{across:?}");
    let down = text.lines().count();
    assert!(down < 32_800, "{down}");
}

#[test]
fn a_page_cannot_name_a_file_without_an_end() {
    let page = ".TH A 1\n.SH NAME\na \\- b\n.so /dev/zero\n";
    let tree = Tree::new(
        "endless",
        &[("man1/a.1", page), ("man1/b.1", ".so /dev/zero\n")],
    );
    let out = tree.man(&["a"]);
    assert!(String::from_utf8(out.stdout).unwrap().contains("a - b"));
    assert!(String::from_utf8(out.stderr)
        .unwrap()
        .starts_with("man: can't open /dev/zero: not a regular file\n"));
    // An absolute name does not make a page another name, so b has no text.
    assert_eq!(tree.man(&["b"]).status.code(), Some(3));
}

/// Somebody else wrote the page, and to read it must do no more than show it.
#[test]
fn a_page_reaches_nothing_outside_of_its_folders() {
    let outside = Tree::new(
        "outside",
        &[
            ("text", "SECRET\n"),
            ("eqn", "SECRET\n"),
            ("pic", "box \"SECRET\"\n"),
        ],
    );
    let from = outside.0.canonicalize().unwrap();
    let from = from.display();
    let page = format!(
        "'\\\" ep\n.TH A 1\n.SH NAME\na \\- b\n.SH TEXT\n.cf {from}/text\n.trf {from}/text\n\
         .so {from}/text\n.so man1/link\n.so man1/../../{}/text\n.de X\n.so {from}/text\n..\n.X\n\
         .EQ\ninclude \"{from}/eqn\"\n.EN\n.PS\ncopy \"{from}/pic\"\nbox \"inside\"\n.PE\n\
         .so man1/part\nlast\n",
        outside.0.file_name().unwrap().display()
    );
    let tree = Tree::new("inside", &[("man1/a.1", &page), ("man1/part", "a part\n")]);
    std::os::unix::fs::symlink(outside.0.join("text"), tree.0.join("man1/link")).unwrap();
    let out = tree.man(&["a"]);
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(!text.contains("SECRET"), "{text}");
    assert!(
        text.contains("inside") && text.contains("a part last"),
        "{text}"
    );
}

#[test]
fn a_page_does_nothing_in_another_program() {
    let page = ".TH A 1\n.SH NAME\na \\- b\n.SH TEXT\n\\X'html:<script>evil()</script>'one\n\
                \\X'ps: exec (evil) run'two\n\\X'ps: import /etc/evil 0 0 9 9 9'three\n\
                \\X'ps:exec [/OpenAction << /S /JavaScript /JS (evil) >> /DOCVIEW pdfmark'four\n\
                \\X'ps:exec [/Rect [0 0 9 9] /Action << /Subtype /Launch /File (evil) >> /ANN pdfmark'\n\
                \\X'ps:exec [/Rect [0 0 9 9] /Action << /Subtype /URI /URI (https://good.example/) \
                >> /ANN pdfmark'\
                five\n.UR javascript:evil()\nsix\n.UE\n.UR https://good.example/\nseven\n.UE\n\
                \\X'html:<img src=\"&#104;ttps://evil.example/\" alt=\"\">'\\V[WHOSE]\n\
                .UR //evil.example/\neight\n.UE\n.br\n\
                .output x X devtag:.block <p><img src=\"&#47;&#47;evil.example/\" alt=\"\"></p>\n\
                .output x X devtag:.block <p>\\V[WHOSE] &evil</p>\n\
                .output x X devtag:.block <p>a &amp; b</p>\n";
    let page = page.replace("&evil", "&lt;");
    let tree = Tree::new("drivers", &[("man1/a.1", &page)]);
    for device in ["", "-Thtml", "-Tps", "-Tpdf"] {
        let out = Command::new(env!("CARGO_BIN_EXE_man"))
            .args(Some(device).filter(|device| !device.is_empty()))
            .arg("a")
            .env("MANPATH", &tree.0)
            .env("WHOSE", "evil")
            .output()
            .unwrap();
        if device.is_empty() {
            // On a terminal, an address is only text.
            assert!(!String::from_utf8_lossy(&out.stdout).contains("evil\n"));
            continue;
        }
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(!text.is_empty() && !text.contains("evil"), "{device}");
        assert!(device == "-Tps" || text.contains("https://good.example/"));
        assert!(device != "-Thtml" || text.contains("<p>a &amp; b</p>"));
    }
}

/// The tree of a page is its hierarchy, and not everything that is above it.
#[test]
fn a_page_reaches_no_home_folder() {
    let page = ".TH A 1\n.SH NAME\na \\- b\n.cf secret\n.cf ../secret\n.cf doc/secret\n\
                .so man1/part.1\nlast\n";
    let part = "a part\n";
    let tree = Tree::new(
        "home",
        &[
            ("secret", "SECRET\n"),
            ("a.1", page),
            ("man/a.1", page),
            ("manuals/a.1", page),
            ("man1/a.1", page),
            ("doc/man1/a.1", page),
            ("doc/man1/part.1", part),
            ("doc/mann/a.n", page),
            ("empty/x", ""),
        ],
    );
    let given = |args: &[&str], input: Stdio, (common, folder): (&str, &Path)| {
        let out = Command::new(env!("CARGO_BIN_EXE_man"))
            .args(args)
            .current_dir(&tree.0)
            .env(common, folder)
            .env("MANPATH", tree.0.join("empty"))
            .stdin(input)
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    let home = ("HOME", &*tree.0);
    let man = |file: &str, input: Stdio| given(&["-l", file], input, home);
    for (file, whole) in [
        ("a.1", false),
        ("man/a.1", false),
        ("manuals/a.1", false),
        ("man1/a.1", false),
        ("doc/man1/a.1", true),
        ("doc/mann/a.n", true),
    ] {
        let text = man(file, Stdio::null());
        assert!(
            !text.contains("SECRET") && text.contains("last"),
            "{file}: {text}"
        );
        assert_eq!(text.contains("a part"), whole, "{file}: {text}");
    }
    let text = man("-", fs::File::open(tree.0.join("a.1")).unwrap().into());
    assert!(!text.contains("SECRET") && text.contains("last"), "{text}");
    // However the page is named, and also in the folder for temporary files.
    for common in [home, ("TMPDIR", &tree.0)] {
        for file in ["./a.1", "man1/a.1", "./man1/a.1"] {
            let whole = tree.0.join(file);
            for file in [file, whole.to_str().unwrap()] {
                for args in [&["-l", file][..], &[file]] {
                    let text = given(args, Stdio::null(), common);
                    let safe = !text.contains("SECRET") && !text.contains("a part");
                    assert!(safe && text.contains("last"), "{common:?} {args:?}: {text}");
                }
            }
        }
    }
    // A folder that the user names is a hierarchy whatever it holds.
    let whole = tree.0.join("man1/a.1");
    let out = tree.man(&["-l", whole.to_str().unwrap()]);
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("SECRET"), "{text}");
}

/// Whoever runs man may read the file. Only catman leaves such a page out.
#[test]
fn a_page_can_be_a_link_to_a_file_elsewhere() {
    let elsewhere = Tree::new("elsewhere", &[("ls.1", MAN)]);
    let tree = Tree::new("linked", &[("man1/x.1", MAN)]);
    std::os::unix::fs::symlink(elsewhere.0.join("ls.1"), tree.0.join("man1/ls.1")).unwrap();
    let out = tree.man(&["ls"]);
    assert!(String::from_utf8(out.stdout)
        .unwrap()
        .contains("list files"));
}

#[test]
fn a_loop_in_a_page_ends() {
    let page = ".TH A 1\n.SH NAME\na \\- b\n.while 1 x\n";
    let recursive =
        ".TH B 1\n.SH NAME\nb \\- c\n.de X\n.nr n +1\n.X\\\\$1\\\\$1\n..\n.de Y\n.Y\n..\n.Y\n";
    let endless = |request| format!(".TH A 1\n.SH NAME\na \\- b\n.while 1 {request}\n");
    let picture = ".TH A 1\n.SH NAME\na \\- b\n.PS\nfor i = 1 to 1000000000 do { x = i }\n.PE\n";
    let large = "a line of a long file\n".repeat(20_000);
    let string = ".TH A 1\n.SH NAME\na \\- b\n.ds x abcdefgh\n.while 1 .as x \\\\*x\n";
    let table = |rows| {
        let rows = "a\tb\n".repeat(rows);
        format!("'\\\" t\n.TH A 1\n.SH NAME\na \\- b\n.TS\nl l.\n{rows}.TE\n")
    };
    let tree = Tree::new(
        "loop",
        &[
            ("man1/a.1", page),
            ("man1/b.1", recursive),
            ("man1/c.1", &endless(".so man1/large")),
            ("man1/d.1", &endless(".cf man1/large")),
            ("man1/e.1", &endless(".so man1/missing")),
            ("man1/g.1", string),
            ("man1/large", &large),
            ("man1/p.1", &format!("'\\\" p\n{}", picture.repeat(100))),
            ("man1/t.1", &table(200_000)),
            ("man1/u.1", &table(3000)),
        ],
    );
    for name in ["a", "b", "c", "d", "e", "g", "p", "t"] {
        // Drivers and the program for tables keep a lot too.
        let devices = ["-Tutf8", "-Thtml", "-Tpdf"].iter();
        for device in devices.take(if matches!(name, "a" | "t") { 3 } else { 1 }) {
            let out = tree.man(&[device, name]);
            let err = String::from_utf8(out.stderr).unwrap();
            assert!(err.contains("fatal error"), "{name} {device}: {err}");
            assert!(out.stdout.is_empty(), "{name} {device}");
        }
    }
    // The table of a real page can be long.
    let out = tree.man(&["u"]);
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(text.matches("a   b").count(), 3000);
}

/// The reference ends with this status, too, and shows the text without the picture. It takes
/// the first line for the program that the page needs only without a byte order mark.
#[test]
fn a_picture_that_fails_is_in_the_status() {
    let page = |first: &str, size| {
        format!(
            "{first}'\\\" p\n.TH A 1\n.SH NAME\na \\- b\n.PP\nbefore\n.PS\nbox wid 1/{size} \"in\"\n\
             .PE\nbehind\n"
        )
    };
    let (wrong, marked) = (page("", 0), page("\u{feff}", 1));
    let tree = Tree::new("picture", &[("man1/a.1", &wrong), ("man1/b.1", &marked)]);
    let out = tree.man(&["a"]);
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(3));
    assert!(text.contains("before") && text.contains("behind"), "{text}");
    let out = tree.man(&["b"]);
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        out.status.success() && text.contains("│   in    │"),
        "{text}"
    );
}

/// The index of the reference is not a file that a suite can have.
#[test]
fn patterns_match_every_name_of_a_page() {
    let tree = Tree::new(
        "names",
        &[
            ("man1/foo.1", MAN),
            ("man8/bar.8", MAN),
            (
                "index.db",
                "wonderland-man-index 1\n\
                 E\tfoo\t1\t1\t0\t0\tA\t\t\t\tfirst\n\
                 E\tbar\t8\t8\t0\t0\tA\t\t\t\tsecond\n\
                 E\tfoobar\t8\t8\t0\t0\tC\tbar\t\t\tsecond\n",
            ),
        ],
    );
    let files = |args: &[&str]| {
        let text = String::from_utf8(tree.man(args).stdout).unwrap();
        let names = text
            .lines()
            .map(|l| l.rsplit('/').next().unwrap().to_owned());
        names.collect::<Vec<_>>()
    };
    let found = files(&["-w", "--regex", "--names-only", "^foo"]);
    assert_eq!(found, ["foo.1", "bar.8"]);
    let found = files(&["-w", "--wildcard", "--names-only", "foo*"]);
    assert_eq!(found, ["foo.1", "bar.8"]);
}

#[test]
fn a_browser_gets_the_page_in_a_file_that_goes_away() {
    let browser = "cat \"$1\"\necho \"$1\"\n";
    let tree = Tree::new("browser", &[("man1/ls.1", MAN), ("browser", browser)]);
    let command = format!("-Hsh {} %s", tree.0.join("browser").display());
    let out = tree.man(&[&command, "ls"]);
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("<h1>LS(1)</h1>"), "{text}");
    let file = text.lines().last().unwrap();
    assert!(
        file.ends_with(".html") && !PathBuf::from(file).exists(),
        "{file}"
    );
}
