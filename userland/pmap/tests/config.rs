use std::process::Command;

/// A disk without room, which here is a limit of no bytes, leaves no part of the file. That
/// would keep the next -N from writing it.
#[test]
fn no_part_of_a_configuration_file_stays() {
    let file = std::env::temp_dir().join(format!("pmap-config-{}", std::process::id()));
    let run = |limit: &str| {
        let script = format!("trap '' XFSZ; {limit} exec \"$0\" -N \"$1\"");
        let mut command = Command::new("sh");
        command.args(["-c", &script, env!("CARGO_BIN_EXE_pmap")]);
        command.arg(&file).output().unwrap()
    };
    let failed = run("ulimit -f 0;");
    assert_eq!(failed.status.code(), Some(1), "{failed:?}");
    assert!(!file.exists());
    let done = run("");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::remove_file(file).unwrap();
    assert!(done.status.success(), "{done:?}");
    assert!(text.ends_with("#ShowPath\n"));
}
