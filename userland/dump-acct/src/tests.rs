use super::*;

fn record(comm: &[u8], flag: u8, tty: u16, uid: u32, btime: u32) -> [u8; bu_acct::RECORD] {
    let mut r = [0u8; bu_acct::RECORD];
    r[0] = flag;
    r[1] = 3;
    r[2..4].copy_from_slice(&tty.to_ne_bytes());
    r[4..8].copy_from_slice(&256u32.to_ne_bytes());
    r[8..12].copy_from_slice(&uid.to_ne_bytes());
    r[16..20].copy_from_slice(&100u32.to_ne_bytes());
    r[20..24].copy_from_slice(&1u32.to_ne_bytes());
    r[24..28].copy_from_slice(&btime.to_ne_bytes());
    r[28..32].copy_from_slice(&150.0f32.to_ne_bytes());
    r[32..34].copy_from_slice(&7u16.to_ne_bytes());
    r[36..38].copy_from_slice(&((2u16 << 13) | 1093).to_ne_bytes());
    r[48..48 + comm.len()].copy_from_slice(comm);
    r
}

#[test]
fn a_line_has_every_field_in_its_column() {
    let r = Record::parse(&record(b"make", bu_acct::AFORK, 136 << 8 | 1, 4000000, 1700000060));
    let text = line(&r, &mut Terminals::without_dev(), &Clock::utc());
    assert_eq!(
        String::from_utf8(text).unwrap(),
        "make            |v3|     7.00|     0.00|   150.00|4000000|     0| 69952.00|     0.00|     100|       1| F   |       1|pts/1   |Tue Nov 14 22:14:20 2023\n"
    );
}

#[test]
fn control_characters_in_names_print_as_they_are() {
    let r = Record::parse(&record(b"a\x01b\n", 0, 0, 0, 1700000000));
    let text = line(&r, &mut Terminals::without_dev(), &Clock::utc());
    assert!(text.starts_with(b"a\x01b\n            |v3|"));
    assert!(text.ends_with(b"|__      |Tue Nov 14 22:13:20 2023\n"));
}

fn call(args: &[&str]) -> (u8, Vec<u8>, String) {
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let status = run(&args, &mut out, &mut err);
    (status, out, String::from_utf8(err).unwrap())
}

#[test]
fn argument_errors() {
    let (status, _, err) = call(&[]);
    assert_eq!(status, 1);
    assert!(err.starts_with("dump-acct: no accounting file named\n"));
    for bad in ["abc", "0", "-2"] {
        let (status, out, err) = call(&["-n", bad, "f"]);
        assert_eq!((status, out.len()), (1, 0), "{bad}");
        assert_eq!(err, "dump-acct: number of lines to print must be positive and non-zero\n");
    }
    let (status, _, err) = call(&["-R", "--format", "2", "f"]);
    assert_eq!(status, 1);
    assert!(err.contains("only version 3"));
}

#[test]
fn unknown_long_options_warn_and_the_run_goes_on() {
    let (status, _, err) = call(&["--bogus", "-n", "--x", "missing-file"]);
    // "--x" is -n's value here, so the count is invalid; --bogus only warns.
    assert_eq!(status, 1);
    assert_eq!(
        err,
        "dump-acct: unrecognized option '--bogus'\ndump-acct: number of lines to print must be positive and non-zero\n"
    );
    let (status, _, err) = call(&["--bogus", "missing-file"]);
    assert_eq!(status, 0);
    assert!(err.ends_with("couldn't open file 'missing-file': No such file or directory\n"), "{err}");
}
