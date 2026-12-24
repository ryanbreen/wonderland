use super::*;

fn record(comm: &[u8], flag: u8, uid: u32) -> Record {
    let mut r = [0u8; bu_acct::RECORD];
    r[0] = flag;
    r[1] = 3;
    r[8..12].copy_from_slice(&uid.to_ne_bytes());
    r[16..20].copy_from_slice(&1030u32.to_ne_bytes());
    r[20..24].copy_from_slice(&1u32.to_ne_bytes());
    r[24..28].copy_from_slice(&1700000700u32.to_ne_bytes());
    r[32..34].copy_from_slice(&2900u16.to_ne_bytes());
    r[34..36].copy_from_slice(&700u16.to_ne_bytes());
    r[42..44].copy_from_slice(&2100u16.to_ne_bytes());
    r[44..46].copy_from_slice(&13u16.to_ne_bytes());
    r[46..48].copy_from_slice(&2u16.to_ne_bytes());
    r[48..48 + comm.len()].copy_from_slice(comm);
    Record::parse(&r)
}

fn with(args: &[&str]) -> Settings {
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    settings(&args, &mut Vec::new(), &mut Vec::new()).ok().unwrap()
}

/// acct(5) of macOS: 40 bytes for each command, the name first.
#[cfg(target_os = "macos")]
#[test]
fn a_file_of_macos() {
    let mut record = [0u8; 40];
    record[..10].copy_from_slice(b"softwareup");
    record[10..12].copy_from_slice(&96u16.to_ne_bytes());
    record[16..20].copy_from_slice(&1_700_000_700u32.to_ne_bytes());
    record[32..36].copy_from_slice(&u32::MAX.to_ne_bytes());
    record[36] = bu_acct::ASU;
    let path = std::env::temp_dir().join(format!("lastcomm-macos-{}", std::process::id()));
    std::fs::write(&path, record.repeat(2)).unwrap();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    assert_eq!(run(&["-f".into(), path.clone().into()], &mut out, &mut err), 0);
    std::fs::remove_file(path).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert_eq!((text.lines().count(), err.len()), (2, 0));
    assert!(text.starts_with("softwareup       S     root     __         1.50 secs "), "{text}");
}

fn shown(user: &str, tty: &str) -> Shown {
    Shown { user: user.into(), tty: tty.into() }
}

#[test]
fn lines_show_the_user_and_terminal_or_the_faults() {
    let r = record(b"a\x01b", bu_acct::AFORK, 4000002);
    let s = shown("4000002", "pts/2");
    let clock = Clock::utc();
    assert_eq!(
        String::from_utf8(with(&[]).line(&r, &s, &clock)).unwrap(),
        "a?b               F    4000002  pts/2     36.00 secs Tue Nov 14 22:25\n"
    );
    assert_eq!(
        String::from_utf8(with(&["-p", "--pid"]).line(&r, &s, &clock)).unwrap(),
        "a?b               F      2100min     13maj    2swp  36.00 secs Tue Nov 14 22:25 1030 1\n"
    );
    assert!(with(&["--print-controls"]).line(&r, &s, &clock).starts_with(b"a\x01b "));
}

#[test]
fn any_name_selects_unless_strict() {
    let r = record(b"sh", 0, 0);
    let s = shown("root", "pts/2");
    for (args, want) in [
        (&[][..], true),
        (&["vi"][..], false),
        (&["vi", "root"][..], true),
        (&["--tty", "pts/2", "vi"][..], true),
        (&["--command", "vi", "--user", "root"][..], true),
        (&["--strict-match", "--command", "sh", "--user", "root"][..], true),
        (&["--strict-match", "--command", "sh", "--user", "nobody"][..], false),
        (&["--strict-match", "--command", "sh", "--command", "vi"][..], false),
        // A bare word must be the command, user, and terminal at once.
        (&["--strict-match", "sh", "root", "pts/2"][..], false),
    ] {
        assert_eq!(with(args).selects(&r, &s), want, "{args:?}");
    }
}

#[test]
fn files_default_and_errors_are_reported() {
    assert_eq!(with(&[]).files, [OsString::from(bu_acct::DEFAULT_FILE)]);
    assert_eq!(with(&["-f", "a", "--file", "b"]).files, [OsString::from("a"), "b".into()]);
    let mut err = Vec::new();
    let status = run(&["-f".into()], &mut Vec::new(), &mut err);
    assert_eq!(status, 1);
    assert!(String::from_utf8(err).unwrap().starts_with("lastcomm: option requires an argument -- 'f'\n"));
}
