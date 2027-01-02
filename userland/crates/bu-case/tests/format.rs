use bu_case::{first_difference, normalize_stderr, Fixture, Goldens, Suite};
use std::fs;
use std::os::unix::fs::PermissionsExt;

#[test]
fn owner_ids_expand_only_where_the_entry_asks() {
    use std::os::unix::fs::MetadataExt;
    let fixture = Fixture::parse(
        r#"{"entries":[
        {"path":"map","kind":"file","text":"+{uid} a:41\n+{gid} b:42\n","owner_ids":true,"mtime":12345},
        {"path":"plain","kind":"file","text":"{uid}"}
    ]}"#,
    )
    .unwrap();
    let root = std::env::temp_dir().join(format!("bu-case-owner-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fixture.materialize(&root).unwrap();
    let owner = fs::metadata(root.join("map")).unwrap();
    let map = fs::read_to_string(root.join("map")).unwrap();
    let plain = fs::read_to_string(root.join("plain")).unwrap();
    fs::remove_dir_all(root).unwrap();

    assert_eq!(
        map,
        format!("+{} a:41\n+{} b:42\n", owner.uid(), owner.gid())
    );
    assert_eq!(owner.mtime(), 12345);
    assert_eq!(plain, "{uid}");
}

/// A folder of its own for a test, with the umask of the test's process.
fn scratch(name: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("bu-case-{name}-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    root
}

#[test]
fn a_fixture_is_made_as_it_says_in_any_order() {
    use std::os::unix::fs::MetadataExt;
    let fixture = Fixture::parse(
        r#"{"entries":[
        {"path":"shut/link","kind":"symlink","target":{"hex":"6461ff"}},
        {"path":"shut/data","kind":"file","hex":"00fF61","repeat":3,
         "parts":[{"at":2,"hex":"4243"},{"at":8,"hex":"7a"}],"mode":"0640","mtime":1234567890},
        {"path":"shut","kind":"directory","mode":"0750","mtime":86400},
        {"path":"closed","kind":"directory","mode":"0"},
        {"path":"closed/plain","kind":"file","text":"é{uid}\n","mode":"4755"},
        {"path":"closed/none","kind":"file"},
        {"path":"closed/in","kind":"directory","mode":"0500","mtime":7},
        {"path":"closed/in/ner","kind":"directory","mode":"0111","mtime":8},
        {"path":"closed/in/ner/most","kind":"file"},
        {"path":"closed.d","kind":"file"}
    ]}"#,
    )
    .unwrap();
    let root = scratch("fixture");
    fixture.materialize(&root).unwrap();
    // A second time, the folder is not empty.
    let again = fixture.materialize(&root).unwrap_err();
    let link = root.join("closed-link");
    let closed = fs::metadata(root.join("closed")).unwrap().mode() & 0o7777;
    fs::set_permissions(root.join("closed"), fs::Permissions::from_mode(0o700)).unwrap();
    let modes = ["shut", "shut/data", "closed/plain", "closed/none", "closed/in", "closed/in/ner"]
        .map(|name| fs::metadata(root.join(name)).unwrap().mode() & 0o7777);
    let times = ["shut", "shut/data", "closed/in", "closed/in/ner"]
        .map(|name| fs::metadata(root.join(name)).unwrap().mtime());
    for name in ["closed/in", "closed/in/ner"] {
        fs::set_permissions(root.join(name), fs::Permissions::from_mode(0o700)).unwrap();
    }
    let data = fs::read(root.join("shut/data")).unwrap();
    let plain = fs::read_to_string(root.join("closed/plain")).unwrap();
    let none = fs::read(root.join("closed/none")).unwrap();
    let target = fs::read_link(root.join("shut/link")).unwrap();
    // An empty folder behind a link, and no folder at all, are refused too.
    fs::create_dir(root.join("empty")).unwrap();
    std::os::unix::fs::symlink("empty", &link).unwrap();
    let behind = fixture.materialize(&link).unwrap_err();
    let absent = fixture.materialize(&root.join("absent")).unwrap_err();
    fs::remove_dir_all(root).unwrap();

    assert_eq!(data, b"\x00\xffBC\xffa\x00\xffz");
    assert_eq!((plain.as_str(), none.as_slice()), ("é{uid}\n", &b""[..]));
    assert_eq!((modes, closed), ([0o750, 0o640, 0o4755, 0o644, 0o500, 0o111], 0));
    assert_eq!(times, [86400, 1234567890, 7, 8]);
    assert_eq!(target.as_os_str().as_encoded_bytes(), b"da\xff");
    for error in [again, behind, absent] {
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    }
}

#[test]
fn a_name_that_the_host_refuses_keeps_its_error() {
    let long = "x".repeat(4096);
    let entry = format!(r#"{{"entries":[{{"path":"{long}","kind":"file"}}]}}"#);
    let root = scratch("refused");
    let error = Fixture::parse(&entry).unwrap().materialize(&root).unwrap_err();
    fs::remove_dir_all(root).unwrap();
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidFilename);
    assert!(error.raw_os_error().is_some());
}

#[test]
fn a_path_cannot_leave_the_fixture() {
    let entry = |path: &str| Fixture::parse(&format!(r#"{{"entries":[{path}]}}"#)).map(drop);
    let folder = r#"{"path":"d","kind":"directory"}"#;
    let link = r#"{"path":"l","kind":"symlink","target":".."}"#;
    entry(&format!(r#"{folder},{link},{{"path":"d/...","kind":"file"}}"#)).unwrap();
    for path in ["../x", "d/../x", "d/..", "/x", "", ".", "./x", "d/./x", "d//x", "d/", "l/x", "absent/x"] {
        let file = format!(r#"{{"path":"{path}","kind":"file"}}"#);
        let error = entry(&format!("{folder},{link},{file}")).unwrap_err();
        assert!(error.contains(&format!("{path:?}")), "{path}: {error}");
    }
}

#[test]
fn a_mistake_in_a_fixture_is_an_error() {
    let entry = |fields: &str| {
        Fixture::parse(&format!(r#"{{"entries":[{{"path":"a","kind":{fields}}}]}}"#)).map(drop)
    };
    entry(r#""file","text":"x","repeat":16777216"#).unwrap();
    for fields in [
        r#""file","text":"x","hex":"78""#,
        r#""file","hex":"7""#,
        r#""file","hex":"+7""#,
        r#""file","text":"x","repeat":16777217"#,
        r#""file","text":"{uid}","owner_ids":true,"repeat":1677722"#,
        r#""file","text":"xx","repeat":18446744073709551615"#,
        r#""file","hex":"78","owner_ids":true"#,
        r#""file","text":"xy","parts":[{"at":1,"hex":"7878"}]"#,
        r#""file","text":"xy","parts":[{"at":18446744073709551615,"hex":"78"}]"#,
        r#""file","text":"xy","parts":[{"hex":"78"}]"#,
        r#""file","mode":"10000""#,
        r#""file","mode":"+644""#,
        r#""file","mode":"648""#,
        r#""file","mode":420"#,
        r#""file","mtime":-1"#,
        r#""file","target":"x""#,
        r#""directory","text":"x""#,
        r#""symlink","target":"x","mode":"0777""#,
        r#""symlink""#,
        r#""fifo""#,
    ] {
        let error = entry(fields).unwrap_err();
        assert!(error.starts_with("entry 1, \"a\": "), "{fields}: {error}");
    }
    let twice = r#"{"path":"a","kind":"file"},{"path":{"hex":"61"},"kind":"file"}"#;
    assert!(Fixture::parse(&format!(r#"{{"entries":[{twice}]}}"#)).is_err());
    assert!(Fixture::parse(r#"{"entries":[],"entry":[]}"#).is_err());
}

#[test]
fn a_report_is_the_first_difference_as_a_unified_diff() {
    let report = |want: &[u8], got: &[u8]| first_difference(want, got, b"a\n", b"b\n", "0", "1");
    assert_eq!(
        report(b"wrong\n", b"right\n").unwrap(),
        "--- expected.out\n+++ actual.out\n@@ -1 +1 @@\n-wrong\n+right\n"
    );
    assert_eq!(
        report(b"", b"").unwrap(),
        "--- expected.err\n+++ actual.err\n@@ -1 +1 @@\n-a\n+b\n"
    );
    assert_eq!(
        first_difference(b"", b"", b"", b"", "0", "signal:13").unwrap(),
        "--- expected.status\n+++ actual.status\n@@ -1 +1 @@\n-0\n+signal:13\n"
    );
    assert_eq!(first_difference(b"x", b"x", b"", b"", "0", "0"), None);
    let head = "--- expected.out\n+++ actual.out\n";
    // What `diff -u2` of Debian 13 writes for each of these, after its first two lines.
    for (want, got, hunk) in [
        ("1\n2\n3\n4\n5\n6\n7\n", "1\n2\n3\nx\ny\n5\n6\n7\n", "@@ -2,5 +2,6 @@\n 2\n 3\n-4\n+x\n+y\n 5\n 6\n"),
        ("", "1\n", "@@ -0,0 +1 @@\n+1\n"),
        ("1\n2\n", "", "@@ -1,2 +0,0 @@\n-1\n-2\n"),
        ("1\n2\n2\n", "1\n2\n", "@@ -1,3 +1,2 @@\n 1\n 2\n-2\n"),
        ("1\n2", "1\n2\n", "@@ -1,2 +1,2 @@\n 1\n-2\n\\ No newline at end of file\n+2\n"),
        ("0\n1", "1", "@@ -1,2 +1 @@\n-0\n 1\n\\ No newline at end of file\n"),
    ] {
        assert_eq!(report(want.as_bytes(), got.as_bytes()).unwrap(), format!("{head}{hunk}"));
    }
    let bytes = report(b"same\xff\x00", b"same\xfe").unwrap();
    assert!(bytes.contains("offset 4") && bytes.contains("ff 00") && bytes.contains("fe"), "{bytes}");
}

#[test]
fn a_mistake_in_a_suite_is_an_error_with_its_place() {
    let suite = |fields: &str| {
        Suite::parse(&format!(
            "{{\"format\":1,\"program\":\"xz\",\"binary\":\"xz\",\"cases\":[\n\
             {{\"id\":\"good\",\"argv\":[],\"source\":\"manual\",\"fixture\":null}},\n\
             {{\"id\":\"bad\",{fields}}}]}}"
        ))
    };
    let base = r#""argv":["a",{"hex":"ff"}],"source":"gnu""#;
    let parsed = suite(&format!(r#"{base},"env":{{"A":""}},"stdout_prefix_bytes":1048576"#)).unwrap();
    assert_eq!(parsed.cases[1].argv[1].as_encoded_bytes(), b"\xff");
    assert_eq!(parsed.cases[1].timeout.as_millis(), 5000);
    assert!(!parsed.cases[1].own_timeout);
    let own = suite(&format!(r#"{base},"timeout_ms":5000"#)).unwrap();
    assert!(own.cases[1].own_timeout);
    let steps = r#""steps":[{"exit":true}]"#;
    suite(&format!("{base},{steps}")).unwrap();
    let fuzz = r#""fuzz":{"seed":0,"count":2,"mutation":"flip","status":2,"steps":20,"memory":8388608}"#;
    suite(&format!("{base},{fuzz}")).unwrap();
    for (fields, named) in [
        (r#""argv":[],"source":"bsd""#.to_string(), "bsd"),
        (r#""source":"gnu""#.into(), "argv"),
        (r#""argv":[1],"source":"gnu""#.into(), "argv"),
        (r#""argv":["\u0000"],"source":"gnu""#.into(), "NUL"),
        (r#""argv":[{"hex":"00"}],"source":"gnu""#.into(), "NUL"),
        (format!(r#"{base},"fixtures":"x""#), "fixtures"),
        (format!(r#"{base},"fixture":"../x""#), "../x"),
        (format!(r#"{base},"env":{{"":"x"}}"#), "env"),
        (format!(r#"{base},"env":{{"A=B":"x"}}"#), "A=B"),
        (format!(r#"{base},"timeout_ms":0"#), "timeout_ms"),
        (format!(r#"{base},"timeout_ms":60001"#), "timeout_ms"),
        (format!(r#"{base},"timeout_ms":1e3"#), "timeout_ms"),
        (format!(r#"{base},"stdout_prefix_bytes":0"#), "stdout_prefix_bytes"),
        (format!(r#"{base},"stdout_prefix_bytes":1048577"#), "stdout_prefix_bytes"),
        (format!(r#"{base},"stdout_prefix_bytes":1,"stdout_closed":true"#), "stdout_closed"),
        (format!(r#"{base},"stdout_closed":true,{steps}"#), "steps"),
        (format!(r#"{base},{steps},"env":{{"BTEST_KMSG":"1"}}"#), "BTEST_KMSG"),
        (format!(r#"{base},{steps},{fuzz}"#), "fuzz"),
        (format!(r#"{base},"env":{{"BTEST_TIME":"1"}},{fuzz}"#), "BTEST_TIME"),
        (format!(r#"{base},"cross_decode":true,{steps}"#), "cross_decode"),
        (format!(r#"{base},"cross_decode":true,"tree":["x"]"#), "cross_decode"),
        (r#""argv":[],"source":"manual","cross_decode":true"#.into(), "cross_decode"),
    ] {
        let Err(error) = suite(&fields) else { panic!("{fields}") };
        assert!(error.starts_with("case bad: ") && error.contains(named), "{fields}: {error}");
    }
    let whole = |text: &str| Suite::parse(text).map(drop).unwrap_err();
    let one = r#"{"id":"a-0","argv":[],"source":"gnu"}"#;
    let shared = format!(r#"{{"id":"a",{base},{fuzz}}}"#);
    let suite = |cases: &str| format!(r#"{{"format":1,"program":"x","binary":"x","cases":[{cases}]}}"#);
    let plain = one.replace("a-0", "a");
    for (cases, id) in [
        (format!("{one},{one}"), "a-0"),
        (format!("{one},{shared}"), "a-0"),
        (format!("{plain},{shared}"), "a"),
    ] {
        let error = whole(&suite(&cases));
        assert!(error.contains(&format!("case 2: the ID {id} is")), "{cases}: {error}");
    }
    // The cases of these two rows are a-0, a-1, a-0-0, and a-0-1.
    let longer = shared.replace(r#""a","argv""#, r#""a-0","argv""#);
    assert_eq!(Suite::parse(&suite(&format!("{shared},{longer}"))).unwrap().cases.len(), 4);
    assert!(whole("{\"format\":1,\n\"cases\":[}").starts_with("line 2, column 10: "));
    assert!(whole(r#"{"format":2,"program":"x","binary":"x","cases":[]}"#).contains("format"));
    assert!(whole(r#"{"format":1,"program":"x","binary":"x","cases":[]}"#).contains("cases"));
}

#[test]
fn a_status_has_one_spelling() {
    let suite = scratch("status");
    let golden = suite.join("golden");
    fs::create_dir(&golden).unwrap();
    fs::write(golden.join("a.out"), "").unwrap();
    fs::write(golden.join("a.err"), "").unwrap();
    let missing = Goldens::load(&suite, "a").map(drop);
    let load = |text: &str| {
        fs::write(golden.join("a.status"), text).unwrap();
        Goldens::load(&suite, "a").map(|golden| golden.status)
    };
    let good = ["0\n", "255\n", "signal:1\n", "signal:255\n"].map(load);
    let bad = ["", "0", "00\n", "256\n", "-1\n", "+1\n", "1\n\n", "signal:0\n", "signal:01\n", "signal:\n", " 1\n"]
        .map(|text| (text, load(text)));
    fs::remove_dir_all(suite).unwrap();

    assert!(missing.unwrap_err().contains("a.status"));
    assert_eq!(good.map(Result::unwrap), ["0", "255", "signal:1", "signal:255"]);
    for (text, status) in bad {
        assert!(status.is_err_and(|error| error.contains("a.status")), "{text:?}");
    }
}

#[test]
fn a_program_names_itself_only_in_its_own_places() {
    let path = std::path::Path::new("/ours/tar");
    for (raw, golden) in [
        ("tar\ntar x: y\nxtar: y\n", "tar\ntar x: y\nxtar: y\n"),
        ("tar:x\n/ours/tar: no \u{ff}\n", "{prog}:x\n{prog}: no \u{ff}\n"),
        ("/other/tar: a\n", "/other/tar: a\n"),
        ("tar: 'a'? b? tar: c", "{prog}: 'a'? b? {prog}: c"),
        ("a? tar: Try 'tar --help'", "a? {prog}: Try '{prog} --help'"),
        ("Try 'tar --help' or 'tar --usage'\n", "Try '{prog} --help' or 'tar --usage'\n"),
        (
            "or '/ours/tar --usage', '/ours/tar --usage'\nTry '/ours/tar --quoting-style=help'\n",
            "or '{prog} --usage', '/ours/tar --usage'\nTry '{prog} --quoting-style=help'\n",
        ),
        ("tar: tar may be used only on a SELinux kernel.\n", "{prog}: tar may be used only on a SELinux kernel.\n"),
        ("say Try 'tar --help'\n", "say Try 'tar --help'\n"),
    ] {
        // Each \u{ff} here is a character, and one byte that is no text in the input.
        let bytes = |text: &str| text.chars().map(|c| c as u8).collect::<Vec<_>>();
        assert_eq!(normalize_stderr(&bytes(raw), path), bytes(golden), "{raw}");
    }
}

#[test]
fn every_suite_of_the_tree_is_read() {
    let userland = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let folders = |path: &std::path::Path| {
        fs::read_dir(path).unwrap().map(|entry| entry.unwrap().path().join("suite")).collect::<Vec<_>>()
    };
    let suites = [folders(&userland), folders(&userland.join("crates"))].concat();
    let (mut cases, mut errors) = (0, Vec::new());
    for suite in suites.iter().filter(|suite| suite.join("manifest.json").exists()) {
        let text = fs::read_to_string(suite.join("manifest.json")).unwrap();
        let parsed = match Suite::parse(&text) {
            Ok(parsed) => parsed,
            Err(error) => {
                errors.push(format!("{suite:?}: {error}"));
                continue;
            }
        };
        for case in &parsed.cases {
            cases += 1;
            if let Err(error) = Goldens::for_case(suite, case) {
                errors.push(error);
            }
        }
        let Ok(fixtures) = fs::read_dir(suite.join("fixtures")) else { continue };
        for path in fixtures.map(|entry| entry.unwrap().path()) {
            if path.extension().is_some_and(|kind| kind == "json") {
                if let Err(error) = Fixture::parse(&fs::read_to_string(&path).unwrap()) {
                    errors.push(format!("{path:?}: {error}"));
                }
            }
        }
    }
    assert!(errors.is_empty(), "{} errors:\n{}", errors.len(), errors.join("\n"));
    assert!(cases > 14_000, "{cases}");
}
