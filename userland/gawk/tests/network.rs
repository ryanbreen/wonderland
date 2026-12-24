//! GNU Awk connects to these names. Ours refuses them, and must not take one
//! for a command.
use std::process::Command;

#[test]
fn network_files_are_refused() {
    let name = "/inet/tcp/0/127.0.0.1/1";
    let refused = "network files are not supported";
    for (program, out, err) in [
        (
            r#"BEGIN { print (N |& getline x), x, ERRNO }"#,
            format!("-1  {refused}\n"),
            String::new(),
        ),
        (
            r#"BEGIN { print (getline x < N), x, ERRNO }"#,
            format!("-1  {refused}\n"),
            String::new(),
        ),
        (
            r#"BEGIN { print "x" |& N }"#,
            String::new(),
            format!("cannot open two way pipe `{name}' for input/output: {refused}\n"),
        ),
        (
            r#"BEGIN { print "x" > N }"#,
            String::new(),
            format!("cannot redirect to `{name}': {refused}\n"),
        ),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_gawk"))
            .args(["-v", &format!("N={name}"), program])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout), out, "{program}");
        let text = String::from_utf8_lossy(&output.stderr);
        assert!(text.ends_with(&err), "{program}: {text}");
        assert_eq!(err.is_empty(), text.is_empty(), "{program}: {text}");
        let status = if err.is_empty() { 0 } else { 2 };
        assert_eq!(output.status.code(), Some(status), "{program}");
    }
}
