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
