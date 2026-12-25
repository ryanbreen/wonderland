use super::*;

fn parsed(name: &'static str, line: &str) -> Result<Plan, Usage> {
    let words: Vec<_> = line.split(' ').map(str::as_bytes).collect();
    plan(name, &words)
}

#[test]
fn forced_and_record_only() {
    let forced = |action| Plan {
        force: true,
        ..Plan::new(action)
    };
    assert_eq!(parsed("halt", "-fp"), Ok(forced("poweroff")));
    assert_eq!(parsed("reboot", "-f"), Ok(forced("reboot")));
    assert_eq!(parsed("reboot", "-fp"), Ok(forced("reboot")));
    let quiet = parsed("poweroff", "-d").unwrap();
    assert!(!quiet.record && quiet.sync && !quiet.force);
    let hasty = parsed("poweroff", "-n").unwrap();
    assert!(!hasty.record && !hasty.sync);
    let only = parsed("halt", "-wf").unwrap();
    assert!(only.only && only.record);
    assert!(!parsed("reboot", "-w -d").unwrap().record);
}

#[test]
fn operands_and_unknown_options_are_usage_errors() {
    // The reference takes no operands, and stops at `--` like getopt(3).
    for line in ["extra", "-", "-- -w", "-x", "-wdx", "-m", ""] {
        assert_eq!(parsed("halt", line), Err(Usage), "{line:?}");
    }
    // Only Linux has what these need.
    for line in ["-h", "-i", "-k", "-m text"] {
        assert_eq!(parsed("reboot", line).is_ok(), LINUX, "{line:?}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn text_for_the_firmware() {
    for line in ["-m bootloader", "-dmbootloader"] {
        let plan = parsed("reboot", line).unwrap();
        assert_eq!(plan.message.as_deref(), Some(&b"bootloader"[..]));
        assert!(plan.force);
    }
}

#[test]
fn usage_names_the_invoked_command() {
    for name in ["halt", "reboot", "poweroff"] {
        let text = String::from_utf8(usage(name)).unwrap();
        assert!(text.starts_with(&format!(
            "Usage: {name} [-fpwdn] [-hik] [-m TEXT]\nAsk init to {name}. "
        )));
        assert!(text.ends_with(" firmware.\n"));
    }
}

#[test]
fn only_root_may_record_or_stop() {
    // An unprivileged caller is refused before init is asked; `-w` with
    // `-d` writes no record and needs no privilege.
    let needs = |name, line| needs_root(&parsed(name, line).unwrap());
    assert!(needs("halt", "-w"));
    assert!(needs("halt", "-d"));
    assert!(needs("reboot", "-fd"));
    assert!(!needs("halt", "-wd"));
}
