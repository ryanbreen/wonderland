use super::*;

#[test]
fn help_lists_every_option() {
    assert_eq!(bu_opt::unlisted(OPTIONS, HELP), Vec::<String>::new());
}

#[test]
fn the_values_of_lines_and_boot_can_be_words_of_their_own() {
    let args = |text: &str| joined(text.split(' ').map(OsString::from).collect());
    for (given, taken) in [
        ("-n 3 -b -1", "-n3 -b-1"),
        (
            "-rn all -kb 0123456789abcdef-1",
            "-rnall -kb0123456789abcdef-1",
        ),
        ("-n +2 --boot 2", "-n+2 --boot=2"),
        ("-b PRIORITY=3", "-b PRIORITY=3"),
        ("-n x -b -n 4", "-n x -b -n4"),
        ("-un 3", "-un 3"),
        ("-- -n 3", "-- -n 3"),
    ] {
        let words: Vec<_> = args(given)
            .into_iter()
            .map(|word| word.into_string().unwrap())
            .collect();
        assert_eq!(words.join(" "), taken);
    }
}

/// journalctl shows the identifier of a start with hyphens, and hostnamectl without them.
#[test]
fn a_start_goes_by_its_identifier_with_hyphens_and_without() {
    let boots = ["0a1b2c3d-000000000001-00000000000f", "ffffffffffffffffffffffffffffffff"];
    for (word, wanted) in [
        ("0a1b2c3d-000000000001-00000000000f", Some(0)),
        ("0a1b2c3d00000000000100000000000f", Some(0)),
        ("0a1b2c3d-0000-0000-0001-00000000000f", Some(0)),
        ("0a1b2c3d00000000000100000000000f+1", Some(1)),
        ("ffffffff-ffff-ffff-ffff-ffffffffffff-1", Some(0)),
        ("0a1b2c3d00000000000100000000000e", None),
    ] {
        assert_eq!(output::boot(&boots, word), wanted, "{word}");
    }
}
