//! macOS and FreeBSD have their locales as lines of text, and those count as installed.
use std::fs;
use std::os::unix::fs::symlink;
use std::process::Command;

#[test]
fn a_locale_of_text_has_its_values() {
    let root = std::env::temp_dir().join(format!("locale-lines-{}", std::process::id()));
    let own = root.join("qq_QQ.UTF-8");
    let latin = root.join("qq_QQ.ISO8859-1");
    fs::create_dir_all(own.join("LC_MESSAGES")).unwrap();
    fs::create_dir_all(latin.join("LC_MESSAGES")).unwrap();
    for (name, text) in [
        ("LC_CTYPE", "\0"),
        ("LC_COLLATE", "\0"),
        ("LC_NUMERIC", ",\n.\n3\n"),
        (
            "LC_MONETARY",
            "QQQ \nQ\n,\n.\n3\n\n-\n2\n2\n0\n1\n0\n1\n1\n1\n",
        ),
        ("LC_MESSAGES/LC_MESSAGES", "^[qQ]\n^[nN]\nq\nn\n"),
        (
            "LC_TIME",
            "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nl\nA\nB\nC\nD\nE\nF\nG\nH\nI\nJ\nK\nL\n\
             1\n2\n3\n4\n5\n6\n7\nI\nII\nIII\nIV\nV\nVI\nVII\n%T\n%d\n%c\nam\npm\n%+\n",
        ),
    ] {
        fs::write(own.join(name), text).unwrap();
        fs::write(latin.join(name), text).unwrap();
    }
    let run = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_locale"));
        command.args(args).env_clear();
        command.env("LANG", "qq_QQ.UTF-8").env("PATH_LOCALE", &root);
        let done = command.output().unwrap();
        assert_eq!(String::from_utf8_lossy(&done.stderr), "", "{args:?}");
        String::from_utf8(done.stdout).unwrap()
    };
    assert_eq!(run(&["charmap"]), "UTF-8\n");
    let keywords = "decimal_point grouping int_curr_symbol frac_digits int_p_cs_precedes yesexpr \
                    abday am_pm d_fmt mon era";
    let mut args = vec!["-k"];
    args.extend(keywords.split_whitespace());
    assert_eq!(
        run(&args),
        "decimal_point=\",\"\ngrouping=3\nint_curr_symbol=\"QQQ \"\nfrac_digits=2\n\
         int_p_cs_precedes=0\nyesexpr=\"^[qQ]\"\nabday=\"1;2;3;4;5;6;7\"\nam_pm=\"am;pm\"\n\
         d_fmt=\"%d\"\nmon=\"A;B;C;D;E;F;G;H;I;J;K;L\"\nera=\n"
    );
    assert!(run(&["-a"]).contains("qq_QQ.UTF-8\n"));

    // A name without a character set has that of the folder where its links lead to.
    let parts = root.join("parts");
    fs::create_dir(&parts).unwrap();
    for category in [
        "LC_COLLATE",
        "LC_CTYPE",
        "LC_MESSAGES",
        "LC_MONETARY",
        "LC_NUMERIC",
        "LC_TIME",
    ] {
        symlink(latin.join(category), parts.join(category)).unwrap();
    }
    symlink("qq_QQ.ISO8859-1", root.join("alias")).unwrap();
    symlink("alias", root.join("again")).unwrap();
    symlink("qq_QQ.UTF-8", root.join("other")).unwrap();
    for (name, codeset) in [
        ("alias", "ISO8859-1\n"),
        ("again", "ISO8859-1\n"),
        ("parts", "ISO8859-1\n"),
        ("other", "UTF-8\n"),
    ] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_locale"));
        command.arg("charmap").env_clear();
        command.env("LANG", name).env("PATH_LOCALE", &root);
        let done = command.output().unwrap();
        assert_eq!(String::from_utf8_lossy(&done.stdout), codeset, "{name}");
    }
    fs::remove_dir_all(&root).unwrap();
}
