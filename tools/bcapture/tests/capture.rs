use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

#[test]
fn option_error_uses_portable_program_name() {
    let tmp = tempdir().unwrap();
    fs::write(
        tmp.path().join("manifest.json"),
        r#"{"format":1,"program":"cat","binary":"cat","cases":[
        {"id":"bad","source":"gnu","argv":["-z"]}]}"#,
    )
    .unwrap();
    capture(tmp.path());
    let err = fs::read_to_string(tmp.path().join("golden/bad.err")).unwrap();
    assert!(
        err.starts_with("{prog}: invalid option") && err.contains("Try '{prog} --help'"),
        "{err}"
    );
}

// A manual case's ORACLE row records where its golden came from. A recapture
// replaces the GNU rows and keeps the manual ones, dropping rows of cases the
// manifest no longer has.
#[test]
fn recapture_keeps_manual_oracle_rows() {
    let tmp = tempdir().unwrap();
    fs::write(
        tmp.path().join("manifest.json"),
        r#"{"format":1,"program":"cat","binary":"cat","cases":[
        {"id":"bad","source":"gnu","argv":["-z"]},
        {"id":"held","source":"manual","argv":["-u"]}]}"#,
    )
    .unwrap();
    fs::create_dir(tmp.path().join("golden")).unwrap();
    let manual = "held\tmanual: cat -u, image sha256:00, process fixture\n";
    fs::write(
        tmp.path().join("golden/ORACLE"),
        format!("bad\tstale\n{manual}gone\tmanual: removed case\n"),
    )
    .unwrap();
    capture(tmp.path());
    let oracle = fs::read_to_string(tmp.path().join("golden/ORACLE")).unwrap();
    let rows: Vec<_> = oracle.lines().collect();
    assert_eq!(rows.len(), 2, "{oracle}");
    assert!(rows[0].starts_with("bad\t") && rows[0] != "bad\tstale", "{oracle}");
    assert_eq!(format!("{}\n", rows[1]), manual);
}

// A run captures the cases that are new or not as the last commit has them, or the ones it names, and writes no
// golden of another case. What it writes has the ordinary mode, for the account that replays it.
#[test]
fn only_new_changed_or_named_cases_are_captured() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    for name in ["inputs", "fixtures"] {
        fs::create_dir(dir.join(name)).unwrap();
    }
    let manifest = |argv: &str, more: &str| {
        let text = format!(
            r#"{{"format":1,"program":"cat","binary":"cat","cases":[
            {{"id":"same","source":"gnu","argv":[]}},
            {{"id":"row","source":"gnu","argv":[{argv}]}},
            {{"id":"input","source":"gnu","argv":[]}},
            {{"id":"fixture","source":"gnu","argv":["f"],"fixture":"file"}}{more}]}}"#
        );
        fs::write(dir.join("manifest.json"), text).unwrap();
    };
    let fixture = |text: &str| {
        let text = format!(r#"{{"entries":[{{"kind":"file","path":"f","text":"{text}"}}]}}"#);
        fs::write(dir.join("fixtures/file.json"), text).unwrap();
    };
    manifest("", "");
    fixture("one");
    fs::write(dir.join("inputs/input.in"), "one").unwrap();
    capture(dir);
    let git = |args: &[&str]| assert!(Command::new("git").current_dir(dir).args(args).status().unwrap().success());
    git(&["init", "-q"]);
    git(&["add", "."]);
    git(&["-c", "user.name=t", "-c", "user.email=t@example.test", "commit", "-q", "-m", "suite"]);

    let golden = |id: &str| dir.join(format!("golden/{id}.out"));
    // Mark every golden. A capture replaces the mark.
    let captured = |args: &[&str]| {
        let ids = ["same", "row", "input", "fixture", "new"];
        for id in ids {
            fs::write(golden(id), "mark").unwrap();
        }
        let run = Command::new(env!("CARGO_BIN_EXE_bcapture")).arg(dir).args(args).output().unwrap();
        let ids = ids.into_iter().filter(|id| fs::read(golden(id)).unwrap() != b"mark");
        (run.status.success(), ids.collect::<Vec<_>>())
    };
    assert_eq!(captured(&[]), (false, vec![]));
    assert_eq!(captured(&["row"]), (true, vec!["row"]));
    assert_eq!(captured(&["row", "none"]), (false, vec![]));
    assert_eq!(captured(&["--all"]), (true, vec!["same", "row", "input", "fixture"]));
    manifest(r#""-n""#, r#",{"id":"new","source":"gnu","argv":[]}"#);
    fixture("two");
    fs::write(dir.join("inputs/input.in"), "two").unwrap();
    assert_eq!(captured(&[]), (true, vec!["row", "input", "fixture", "new"]));
    let oracle = fs::read_to_string(dir.join("golden/ORACLE")).unwrap();
    let ids: Vec<_> = oracle.lines().map(|row| row.split('\t').next().unwrap()).collect();
    assert_eq!(ids, ["same", "row", "input", "fixture", "new"]);
    let mode = |path| fs::metadata(path).unwrap().permissions().mode();
    assert_eq!(mode(dir.join("golden/new.status")), mode(dir.join("manifest.json")));
    assert_eq!(mode(dir.join("golden/ORACLE")), mode(dir.join("manifest.json")));
}

#[test]
fn option_help_is_never_published() {
    let tmp = tempdir().unwrap();
    fs::write(
        tmp.path().join("manifest.json"),
        r#"{"format":1,"program":"cat","binary":"cat","cases":[
        {"id":"help","source":"gnu","argv":["--hel"]}]}"#,
    )
    .unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_bcapture"))
        .arg(tmp.path())
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(!tmp.path().join("golden/help.out").exists());
}

fn capture(dir: &Path) {
    let result = Command::new(env!("CARGO_BIN_EXE_bcapture"))
        .arg(dir)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn fixture_stdin_diagnostic_and_repeatability() {
    let tmp = tempdir().unwrap();
    let suite = tmp.path();
    for dir in ["fixtures", "inputs", "golden"] {
        fs::create_dir(suite.join(dir)).unwrap();
    }
    fs::write(
        suite.join("manifest.json"),
        r#"{"format":1,"program":"cat","binary":"cat","cases":[
        {"id":"bytes","source":"gnu","argv":["link","-","missing"],"fixture":"tree"},
        {"id":"custom","source":"manual","argv":["--help"]}]}"#,
    )
    .unwrap();
    fs::write(
        suite.join("fixtures/tree.json"),
        r#"{"entries":[
        {"kind":"file","path":"data","hex":"00ff","repeat":2},
        {"kind":"symlink","path":"link","target":"data"}]}"#,
    )
    .unwrap();
    fs::write(suite.join("inputs/bytes.in"), b"stdin\n").unwrap();
    let golden = suite.join("golden");
    fs::write(golden.join("custom.out"), b"manual").unwrap();
    let files = || {
        ["bytes.out", "bytes.err", "bytes.status", "ORACLE"]
            .map(|name| fs::read(golden.join(name)).unwrap())
    };
    capture(suite);
    let first = files();
    assert_eq!(first[0], b"\0\xff\0\xffstdin\n");
    assert_eq!(first[1], b"{prog}: missing: No such file or directory\n");
    assert_eq!(first[2], b"1\n");
    let record = std::str::from_utf8(&first[3]).unwrap();
    assert!(record.starts_with("bytes\tHomebrew gcat\t"));
    assert!(record.contains("GNU coreutils) ") && record.bytes().any(|b| b.is_ascii_digit()));
    capture(suite);
    assert_eq!(files(), first);
    assert_eq!(fs::read(golden.join("custom.out")).unwrap(), b"manual");
}

#[test]
fn yes_prefixes_match_committed_streams_and_sigpipe() {
    let original = Path::new("../../userland/yes/suite");
    let tmp = tempdir().unwrap();
    // Capture the prefix cases alongside the GNU cases. Leave Breenix wording manual.
    let manifest = fs::read_to_string(original.join("manifest.json")).unwrap();
    let mut json = bu_case::json::Json::parse(&manifest).unwrap();
    use bu_case::json::Json;
    let Json::Object(fields) = &mut json else {
        panic!()
    };
    let Some(Json::Array(cases)) = fields.get_mut("cases") else {
        panic!()
    };
    let mut ids = Vec::new();
    for case in cases {
        let Json::Object(case) = case else { panic!() };
        if case.contains_key("stdout_prefix_bytes") {
            case.insert("source".into(), "gnu".into());
        }
        if matches!(case.get("source"), Some(Json::String(source)) if source == "gnu") {
            let Json::String(id) = &case["id"] else {
                panic!()
            };
            ids.push(id.clone());
        }
    }
    fs::write(tmp.path().join("manifest.json"), json.to_string()).unwrap();
    assert!(Command::new(env!("CARGO_BIN_EXE_bcapture"))
        .arg("--linux")
        .arg(tmp.path())
        .status()
        .unwrap()
        .success());
    for required in ["default-y", "multiple-strings"] {
        assert!(ids.iter().any(|id| id == required), "missing {required}");
    }
    let golden = tmp.path().join("golden");
    assert!(golden.join("ORACLE").is_file());
    for id in &ids {
        for ext in ["out", "err", "status"] {
            let file = format!("golden/{id}.{ext}");
            assert_eq!(
                fs::read(tmp.path().join(&file)).unwrap(),
                fs::read(original.join(&file)).unwrap(),
                "{file}"
            );
        }
    }
    assert_eq!(fs::read_dir(golden).unwrap().count(), 3 * ids.len() + 1);
}

#[test]
fn character_count_matches_btest_locale() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("inputs")).unwrap();
    for id in ["default", "bytes"] {
        fs::write(dir.join(format!("inputs/{id}.in")), "é\n").unwrap();
    }
    fs::write(
        dir.join("manifest.json"),
        r#"{"format":1,"program":"wc","binary":"wc","cases":[
        {"id":"default","source":"gnu","argv":["-m"]},
        {"id":"bytes","source":"gnu","argv":["-m"],"env":{"LC_ALL":"C"}}]}"#,
    )
    .unwrap();
    capture(dir);
    assert_eq!(fs::read(dir.join("golden/default.out")).unwrap(), b"2\n");
    assert_eq!(fs::read(dir.join("golden/bytes.out")).unwrap(), b"3\n");
}

#[test]
fn sandbox_writes_and_denials() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    fs::write(
        dir.join("manifest.json"),
        r#"{"format":1,"program":"tee","binary":"tee","cases":[
        {"id":"null","source":"gnu","argv":["/dev/null"]}]}"#,
    )
    .unwrap();
    capture(dir);
    let status = fs::read(dir.join("golden/null.status")).unwrap();
    fs::write(
        dir.join("manifest.json"),
        r#"{"format":1,"program":"timeout","binary":"timeout","cases":[
        {"id":"fork","source":"gnu","argv":["1","true"]}]}"#,
    )
    .unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_bcapture"))
        .arg(dir)
        .output()
        .unwrap();
    assert!(!result.status.success() && !dir.join("golden/fork.status").exists());
    assert_eq!(status, b"0\n");
}

#[test]
fn homebrew_wrappers_cannot_run_host_wc() {
    let tmp = tempdir().unwrap();
    for name in ["env", "nice", "nohup"] {
        fs::write(
            tmp.path().join("manifest.json"),
            format!(
                r#"{{"format":1,"program":"{name}","binary":"{name}","cases":[
            {{"id":"count","source":"gnu","argv":["wc","-c"]}}]}}"#
            ),
        )
        .unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_bcapture"))
            .arg(tmp.path())
            .output()
            .unwrap();
        assert!(
            !result.status.success()
                && String::from_utf8_lossy(&result.stderr).contains("--debian"),
            "{name}"
        );
        assert!(!tmp.path().join("golden/count.out").exists());
    }
}

#[test]
fn clear_uses_the_ncurses_version_probe() {
    let tmp = tempdir().unwrap();
    fs::write(tmp.path().join("manifest.json"),r#"{"format":1,"program":"clear","binary":"clear","cases":[{"id":"keep","source":"gnu","argv":["-x"],"env":{"TERM":"xterm-256color"}}]}"#).unwrap();
    capture(tmp.path());
    assert_eq!(
        fs::read(tmp.path().join("golden/keep.out")).unwrap(),
        b"\x1b[H\x1b[2J"
    );
    assert!(fs::read_to_string(tmp.path().join("golden/ORACLE"))
        .unwrap()
        .contains("Homebrew clear\tncurses "));
}
