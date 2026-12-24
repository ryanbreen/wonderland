use super::*;

/// What a tree of its own prints, with the name of its top left out.
fn listing(words: &[&str], make: impl FnOnce(&Path)) -> String {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let top = std::env::temp_dir().join(format!("tree-{}-{next}", std::process::id()));
    fs::create_dir(&top).unwrap();
    make(&top);
    let words = words.iter().map(OsString::from).collect();
    let Ok(Request::List(options, _)) = options::parse(words) else {
        panic!("the words are a listing")
    };
    let mut out = Vec::new();
    draw::Tree::new(&options, false)
        .list(&mut out, &[&top])
        .unwrap();
    fs::remove_dir_all(&top).unwrap();
    let text = String::from_utf8(out).unwrap();
    text.split_once('\n').unwrap().1.to_owned()
}

fn file(top: &Path, name: &str) {
    fs::write(top.join(name), "text").unwrap();
}

#[test]
fn links_are_followed_once() {
    let text = listing(&["-l", "--charset", "utf8"], |top| {
        fs::create_dir(top.join("a")).unwrap();
        file(top, "a/f");
        std::os::unix::fs::symlink("a", top.join("b")).unwrap();
        std::os::unix::fs::symlink("..", top.join("a/up")).unwrap();
    });
    assert_eq!(
        text,
        "├── a\n│\u{a0}\u{a0} ├── f\n\
         │\u{a0}\u{a0} └── up -> ..  [recursive, not followed]\n\
         └── b -> a  [recursive, not followed]\n\n4 directories, 1 file\n"
    );
}

#[test]
fn a_nearer_gitignore_decides() {
    let text = listing(&["--gitignore", "-i", "--noreport"], |top| {
        fs::create_dir_all(top.join("sub/build")).unwrap();
        fs::create_dir(top.join(".git")).unwrap();
        for name in ["x.o", "y.c", "sub/x.o", "sub/z.o", "sub/build/f"] {
            file(top, name);
        }
        fs::write(top.join(".gitignore"), "*.o\nbuild/\n").unwrap();
        fs::write(top.join("sub/.gitignore"), "!x.o\n").unwrap();
    });
    assert_eq!(text, "sub\nx.o\ny.c\n");
}

#[test]
fn directories_add_up_and_empty_ones_go() {
    let text = listing(&["--du", "--prune", "-J"], |top| {
        fs::create_dir_all(top.join("a/none")).unwrap();
        file(top, "a/f");
        file(top, "g");
        std::os::unix::fs::symlink("a", top.join("link")).unwrap();
    });
    assert!(!text.contains("none") && !text.contains("link"), "{text}");
    assert!(text.contains("\"directories\":2,\"files\":2"), "{text}");
}

#[test]
fn values_come_after_the_whole_word() {
    let parsed = |words: &[&str]| options::parse(words.iter().map(OsString::from).collect());
    let Ok(Request::List(o, operands)) = parsed(&["-La", "2", "x", "--sort=size", "--", "-y"])
    else {
        panic!("a listing")
    };
    assert!(o.all && o.level == Some(2) && o.sort == options::Sort::Size);
    assert_eq!(operands, ["x", "-y"]);
    assert!(matches!(parsed(&["-L", "0"]), Err(e) if e.starts_with("Invalid level")));
    assert!(matches!(parsed(&["-L3d", "x"]), Ok(Request::List(o, _)) if o.directories));
    assert!(parsed(&["--filelimit"]).is_err() && parsed(&["--all"]).is_err());
}
