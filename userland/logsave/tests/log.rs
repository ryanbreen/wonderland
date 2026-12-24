use std::fs;
use std::io::{self, Write};
use std::process::{Command, Stdio};

#[test]
fn stdin_log_contents() -> io::Result<()> {
    let path = std::env::temp_dir().join(format!("logsave-{}.log", std::process::id()));
    for (args, expected) in [
        (
            &[][..],
            "Log of stdin\n\none\x01skip\x02two\n\n----------------\n",
        ),
        (
            &["-a", "-s"][..],
            "old\nLog of stdin\n\nonetwo\n\n----------------\n",
        ),
    ] {
        fs::File::create_new(&path)?.write_all(b"old\n")?;
        let mut child = Command::new(env!("CARGO_BIN_EXE_logsave"))
            .args(args)
            .arg(&path)
            .arg("-")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let input = b"one\x01skip\x02two\n";
        child.stdin.take().unwrap().write_all(input)?;
        let output = child.wait_with_output()?;
        let log = fs::read_to_string(&path)?;
        fs::remove_file(&path)?;
        assert!(output.status.success());
        assert_eq!(output.stdout, input);
        let mut lines: Vec<_> = log.split_inclusive('\n').collect();
        let header = usize::from(!args.is_empty());
        for i in [header + 5, header + 1] {
            let time = lines.remove(i);
            assert_eq!(time.len(), 25);
            assert_eq!(time.matches(':').count(), 2);
        }
        assert_eq!(lines.concat(), expected);
    }
    Ok(())
}

/// The command must not wait for a folder that is not there, nor lose its log.
#[test]
fn log_opens_later() -> io::Result<()> {
    let folder = std::env::temp_dir().join(format!("logsave-late-{}", std::process::id()));
    let log = folder.join("log");
    let output = Command::new(env!("CARGO_BIN_EXE_logsave"))
        .arg(&log)
        .args(["sh", "-c", "echo hi; exit 7"])
        .output()?;
    assert_eq!(output.status.code(), Some(7));
    let shown = "hi\nsh exited with status code 7\n";
    assert_eq!(String::from_utf8_lossy(&output.stdout), shown);
    assert!(!log.exists());
    fs::create_dir(&folder)?;
    let start = std::time::Instant::now();
    let mut saved = String::new();
    while !saved.ends_with("-\n") && start.elapsed().as_secs() < 30 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        saved = fs::read_to_string(&log).unwrap_or_default();
    }
    fs::remove_dir_all(&folder)?;
    assert!(
        saved.starts_with("Log of sh -c echo hi; exit 7 \n"),
        "{saved}"
    );
    assert!(saved.contains(shown), "{saved}");
    Ok(())
}
