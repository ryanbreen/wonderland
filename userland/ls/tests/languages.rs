//! A command in another language, from the environment to the bytes that it writes. The translations are
//! made up here, and stand in a folder beside a copy of the program.
use bu_messages::catalog::build;
use bu_nls::format::{Builder, Category};
use std::{
    ffi::OsStr,
    fs,
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, PermissionsExt},
        process::CommandExt,
    },
    path::PathBuf,
    process::Command,
    time::{Duration, UNIX_EPOCH},
};

const HEADER: &str = "Content-Type: text/plain; charset=UTF-8\nPlural-Forms: nplurals=2; plural=n != 1;\n";

struct Place {
    root: PathBuf,
}
impl Place {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("ls-languages-{name}-{}", std::process::id()));
        fs::create_dir_all(root.join("languages")).unwrap();
        fs::copy(env!("CARGO_BIN_EXE_ls"), root.join("ls")).unwrap();
        Self { root }
    }
    fn put(&self, file: &str, bytes: &[u8]) {
        fs::write(self.root.join("languages").join(file), bytes).unwrap();
    }
    fn translate(&self, language: &str, messages: &[(&str, &str)]) {
        let all: Vec<_> = [("", HEADER)].into_iter().chain(messages.iter().copied()).collect();
        self.put(&format!("{language}.mo"), &build(&all, false));
    }
    fn command(&self, environment: &[(&str, &str)], option: &str) -> Command {
        let mut command = Command::new(self.root.join("ls"));
        command.arg(option).env_clear().envs(environment.iter().copied()).current_dir("/");
        command
    }
    fn says(&self, environment: &[(&str, &str)], option: &str) -> Vec<u8> {
        let output = self.command(environment, option).output().unwrap();
        assert!(!output.status.success());
        output.stderr
    }
}
impl Drop for Place {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

// Words that no installed catalog has for these, because they are no language's.
const WIDTH: &str = "invalid line width";
const TAB: &str = "invalid tab size";
const ENGLISH: &[u8] = b"ls: invalid line width: 'x'\n";

#[test]
fn the_environment_chooses() {
    let place = Place::new("choice");
    place.translate("qaa", &[(WIDTH, "first")]);
    place.translate("qab", &[(WIDTH, "second"), (TAB, "tab")]);
    place.translate("qab_XX", &[(TAB, "country")]);
    place.translate("en", &[(WIDTH, "never")]);
    let first = "ls: first: ‘x’\n".as_bytes();
    let second = "ls: second: ‘x’\n".as_bytes();
    for (environment, expected) in [
        (&[][..], ENGLISH),
        (&[("LANG", "qaa.UTF-8")], first),
        (&[("LANG", "qab.UTF-8"), ("LC_ALL", "qaa.UTF-8")], first),
        (&[("LANG", "qab.UTF-8"), ("LC_MESSAGES", "qaa.UTF-8"), ("LC_ALL", "")], first),
        // A country without the message has that of the language.
        (&[("LANG", "qab_XX.UTF-8")], second),
        (&[("LANG", "qaa.UTF-8"), ("LANGUAGE", "qac:qab:qaa")], second),
        (&[("LANG", "C"), ("LANGUAGE", "qaa")], ENGLISH),
        (&[("LC_ALL", "POSIX"), ("LANG", "qaa.UTF-8")], ENGLISH),
        (&[("LANG", "C.UTF-8"), ("LANGUAGE", "qaa")], "ls: invalid line width: ‘x’\n".as_bytes()),
        (&[("LANG", "en_US.UTF-8")], "ls: invalid line width: ‘x’\n".as_bytes()),
        // English comes before the rest of the list.
        (&[("LANG", "qaa.UTF-8"), ("LANGUAGE", "en:qaa")], "ls: invalid line width: ‘x’\n".as_bytes()),
        // A name is never a path.
        (&[("LANG", "../languages/qaa.UTF-8")], "ls: invalid line width: ‘x’\n".as_bytes()),
    ] {
        let said = place.says(environment, "-wx");
        assert_eq!(String::from_utf8_lossy(&said), String::from_utf8_lossy(expected), "{environment:?}");
    }
    let said = place.says(&[("LANG", "qab_XX.UTF-8")], "-Tx");
    assert_eq!(String::from_utf8_lossy(&said), "ls: country: ‘x’\n");
}

#[test]
fn a_bad_catalog_leaves_english() {
    let place = Place::new("bad");
    let environment = [("LANG", "qaa.UTF-8")];
    let english = "ls: invalid line width: ‘x’\n";
    let whole = build(&[("", HEADER), (WIDTH, "fine")], false);
    let far = {
        // The table of the translations is past the end.
        let mut bytes = whole.clone();
        bytes[16..20].fill(0xf0);
        bytes
    };
    let escape = build(&[("", HEADER), (WIDTH, "\x1b[2J")], false);
    let latin = build(&[(&b""[..], HEADER.as_bytes()), (WIDTH.as_bytes(), &b"\xff"[..])], false);
    for bytes in [&b""[..], b"\xde\x12\x04\x95", b"no catalog", &whole[..30], &far, &escape, &latin] {
        place.put("qaa.mo", bytes);
        assert_eq!(String::from_utf8_lossy(&place.says(&environment, "-wx")), english);
    }
    place.put("qaa.mo", &whole);
    assert_eq!(String::from_utf8_lossy(&place.says(&environment, "-wx")), "ls: fine: ‘x’\n");
    // A translation with a part that is not there is none, and one may have them in another order.
    let message = "invalid argument %s for %s";
    for (text, expected) in [("%2$s: %1$s", "ls: ‘--sort’: ‘x’"), ("%s %s %s", "ls: invalid argument ‘x’ for ‘--sort’"),
        ("%d %s", "ls: invalid argument ‘x’ for ‘--sort’"), ("%3$s %1$s", "ls: invalid argument ‘x’ for ‘--sort’")] {
        place.translate("qaa", &[(message, text)]);
        let said = String::from_utf8(place.says(&environment, "--sort=x")).unwrap();
        assert_eq!(said.lines().next(), Some(expected), "{text}");
    }
    // What stands in a part is never read as a template.
    let said = String::from_utf8(place.says(&environment, "--sort=%1$s%s")).unwrap();
    assert!(said.starts_with("ls: invalid argument ‘%1$s%s’ for"), "{said}");
}

#[test]
fn other_character_sets() {
    let place = Place::new("sets");
    place.translate("qaa", &[(WIDTH, "größer „日“…")]);
    place.put("iso88591.set", &[0, 0, 0xdf, 0xdf, 0, 0, 0, 0, 0xf6, 0xf6, 0, 0, 0, 0x65, 0xe5, 0xc6, 0xfc, 0]);
    let said = place.says(&[("LANG", "qaa.ISO-8859-1")], "-wx");
    assert_eq!(said, b"ls: gr\xf6\xdfer ,,\xc6\xfc\"...: 'x'\n");
    // Without a table, or with one that lacks a letter.
    assert_eq!(place.says(&[("LANG", "qaa.KOI8-R")], "-wx"), ENGLISH);
    place.put("iso88591.set", &[0, 0, 0xdf, 0xdf, 0, 0]);
    assert_eq!(place.says(&[("LANG", "qaa.ISO-8859-1")], "-wx"), ENGLISH);
}

/// The name of a file comes out as in English, whatever the character set, and nothing in it is a sign of
/// our own.
#[test]
fn a_name_keeps_its_bytes() {
    let place = Place::new("parts");
    place.translate("qaa", &[("cannot access %s", "größer %s")]);
    place.put("iso88591.set", &[0, 0, 0xdf, 0xdf, 0, 0, 0, 0, 0xf6, 0xf6, 0, 0]);
    let says = |language: &str, name: &[u8]| {
        let mut command = place.command(&[("LANG", language)], "-d");
        let output = command.arg("--").arg(OsStr::from_bytes(name)).output().unwrap();
        output.stderr.trim_ascii_end().to_owned()
    };
    for name in [&b"\xf4\x8f\xbc\x9b[2J"[..], b"\x9b2J\xe9\x1b", "\u{10ffff}\u{f0000}é".as_bytes()] {
        for (set, words) in [("ISO-8859-1", &b"gr\xf6\xdfer "[..]), ("UTF-8", "größer ".as_bytes())] {
            let english = says(&format!("qzz.{set}"), name);
            let part = english.strip_prefix(b"ls: cannot access ").unwrap();
            let expected = [b"ls: ", words, part].concat();
            let said = says(&format!("qaa.{set}"), name);
            assert_eq!(said.escape_ascii().to_string(), expected.escape_ascii().to_string());
        }
    }
}

#[test]
fn dates_follow_the_language_of_times() {
    let place = Place::new("dates");
    for (language, mark) in [("qaa", "!"), ("qab", "?")] {
        let [old, recent] = [format!("%Y{mark} %b"), format!("%H{mark} %b")];
        place.translate(language, &[("%b %e  %Y", &old), ("%b %e %H:%M", &recent)]);
    }
    // One locale is installed.
    let locales = place.root.join("locales");
    fs::create_dir_all(locales.join("qaa.UTF-8")).unwrap();
    let mut file = Builder::new(Category::named(b"LC_TIME").unwrap(), false);
    for element in 0..159 {
        match element {
            50 => file.words([0]),
            // The character set.
            110 => file.string(b"UTF-8"),
            _ => file.string(format!("m{element}").as_bytes()),
        }
    }
    fs::write(locales.join("qaa.UTF-8/LC_TIME"), file.finish()).unwrap();
    fs::File::create(place.root.join("old")).unwrap().set_modified(UNIX_EPOCH + Duration::from_secs(981_200_000)).unwrap();
    for (environment, expected) in [
        (&[("LC_TIME", "qaa.UTF-8")][..], "2001! m15"),
        (&[("LC_TIME", "qaa.UTF-8"), ("LC_MESSAGES", "C")], "2001! m15"),
        // LANGUAGE has a say in the form alone.
        (&[("LC_TIME", "qaa.UTF-8"), ("LANGUAGE", "qab")], "2001? m15"),
        (&[("LC_TIME", "qaa.UTF-8"), ("LANGUAGE", "qzz:en:qab")], "2001? m15"),
        (&[("LC_TIME", "qaa.UTF-8"), ("LANGUAGE", "en")], "m15  3  2001"),
        // Not installed, either of them.
        (&[("LC_TIME", "qab.UTF-8")], "Feb  3  2001"),
        (&[("LC_TIME", "qaa.UTF-8"), ("LC_MESSAGES", "qab.UTF-8")], "Feb  3  2001"),
        (&[("LC_TIME", "C"), ("LANG", "qaa.UTF-8"), ("LANGUAGE", "qaa")], "Feb  3  2001"),
        (&[("LC_MESSAGES", "qaa.UTF-8")], "Feb  3  2001"),
    ] {
        let output = place.command(environment, "-l").env("TZ", "UTC").env("LOCPATH", &locales).arg(place.root.join("old")).output().unwrap();
        let said = String::from_utf8(output.stdout).unwrap();
        assert!(said.contains(&format!(" {expected} ")), "{environment:?}: {said}");
    }
}

/// Only root can make the program one that runs with more rights.
#[test]
fn a_program_with_more_rights_reads_nothing_beside_it() {
    let place = Place::new("rights");
    place.translate("qaa", &[(WIDTH, "mine")]);
    if fs::metadata(&place.root).unwrap().uid() != 0 {
        return;
    }
    let says = |mode| {
        fs::set_permissions(place.root.join("ls"), fs::Permissions::from_mode(mode)).unwrap();
        let output = place.command(&[("LANG", "qaa.UTF-8")], "-wx").uid(1000).gid(1000).output().unwrap();
        String::from_utf8(output.stderr).unwrap()
    };
    assert_eq!(says(0o755), "ls: mine: ‘x’\n");
    assert_eq!(says(0o4755), "ls: invalid line width: ‘x’\n");
}
