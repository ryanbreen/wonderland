use std::{ffi::OsStr, os::unix::ffi::OsStrExt, process::Command};

#[test]
fn pretty_print_keeps_utf8_comment_endings() {
    let result = Command::new(env!("CARGO_BIN_EXE_gawk"))
        .args(["-o-", "  # voilà \t\nBEGIN{print 1} # 😅"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{:?}", result.stderr);
    assert_eq!(
        result.stdout,
        "# voilà \t\nBEGIN {\n\tprint 1\n}\n\n# 😅\n".as_bytes()
    );
}

#[test]
fn numeric_byte_views_only_skip_ascii_space() {
    let result = Command::new(env!("CARGO_BIN_EXE_gawk"))
        .args(["-M", r#"BEGIN{print "\2405"+1,strtonum("\2050x10")}"#])
        .output()
        .unwrap();
    assert!(result.status.success(), "{:?}", result.stderr);
    assert_eq!(result.stdout, b"1 0\n");
}

#[test]
fn arguments_and_environment_keep_distinct_bytes() {
    let result = Command::new(env!("CARGO_BIN_EXE_gawk"))
        .env(OsStr::from_bytes(b"K\xfd"), OsStr::from_bytes(b"\xfe"))
        .arg(OsStr::from_bytes(b"-vx=\xff"))
        .arg(OsStr::from_bytes(
            b"BEGIN{print x,ARGV[1],ENVIRON[\"K\xfd\"];exit}",
        ))
        .arg(OsStr::from_bytes(b"\x80"))
        .output()
        .unwrap();
    assert!(result.status.success(), "{:?}", result.stderr);
    assert_eq!(result.stdout, b"\xff \x80 \xfe\n");
}

#[test]
fn character_offsets_and_format_precision_share_unit_boundaries() {
    let result = Command::new(env!("CARGO_BIN_EXE_gawk"))
        .env("LC_ALL", "C.UTF-8")
        .arg(
            r#"BEGIN {
            s="\303\251\377z"
            print length(s),substr(s,2,1),index(s,"z"),toupper(s)
            printf "[%4.2s]\n",s
            print match(s,/\377/),RLENGTH
            gsub(/\377/,"!",s); print s
        }"#,
        )
        .output()
        .unwrap();
    assert!(result.status.success(), "{:?}", result.stderr);
    assert_eq!(
        result.stdout,
        b"3 \xff 3 \xc3\x89\xffZ\n[  \xc3\xa9\xff]\n2 1\n\xc3\xa9!z\n"
    );
}

#[test]
fn unmatched_sub() {
    let r = Command::new(env!("CARGO_BIN_EXE_gawk"))
        .arg(r#"BEGIN{$0="a  b c";gsub(/,/,"",$5);print NF,$0}"#)
        .output()
        .unwrap();
    assert_eq!(r.stdout, b"5 a  b c\n");
}

#[test]
fn generated_sum() {
    let sum = (1..=600)
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join("+");
    let r = Command::new(env!("CARGO_BIN_EXE_gawk"))
        .arg(format!("BEGIN{{print {sum}}}"))
        .output()
        .unwrap();
    assert_eq!(r.stdout, b"180300\n");
}

#[test]
fn in_place_editing_leaves_an_unreadable_file_that_a_rule_skips() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let dir = std::env::temp_dir().join(format!("gawk-inplace-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let locked = dir.join("locked");
    fs::write(&locked, "keep\n").unwrap();
    fs::write(dir.join("open"), "2\n").unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0)).unwrap();
    // Root can read it all the same, and then edits it.
    let readable = fs::read(&locked).is_ok();
    let result = Command::new(env!("CARGO_BIN_EXE_gawk"))
        .current_dir(&dir)
        .args(["-e", "BEGINFILE{if (ERRNO) nextfile}", "-i", "inplace"])
        .args(["-e", "{print $1*2}", "locked", "open"])
        .output()
        .unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o600)).unwrap();
    let left = fs::read(&locked).unwrap();
    let edited = fs::read(dir.join("open")).unwrap();
    fs::remove_dir_all(&dir).unwrap();
    assert!(result.status.success(), "{:?}", result.stderr);
    assert_eq!(edited, b"4\n");
    if !readable {
        assert_eq!(left, b"keep\n");
    }
}

/// Debian's gawk has no --csv yet, so no case of the suite can hold this.
#[test]
fn csv_fields_can_be_octal_and_hexadecimal() {
    let result = Command::new(env!("CARGO_BIN_EXE_gawk"))
        .args([
            "--csv",
            "--non-decimal-data",
            r#"BEGIN{$0="010,\"0x10\""; print $1+0,$2+0,$2==16; print $1,$2; print split($0,a),a[2]+0}"#,
        ])
        .output()
        .unwrap();
    assert!(result.status.success(), "{:?}", result.stderr);
    assert_eq!(result.stdout, b"8 16 1\n010 0x10\n2 16\n");
}
