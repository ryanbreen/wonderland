use crate::notes::{parse, Copies, Line, Note, Stop, OPTIONS};
use std::ffi::OsString;

fn line(words: &[&str]) -> Result<Line, Stop> {
    parse(&words.iter().map(OsString::from).collect::<Vec<_>>())
}

fn note(words: &[&str]) -> Note {
    line(words).unwrap().notes[0]
}

#[test]
fn the_help_names_every_option() {
    let missing = bu_opt::unlisted(&OPTIONS, crate::HELP);
    assert!(missing.is_empty(), "{missing:?}");
}

/// The values are what Debian's beep played for the same words.
#[test]
fn numbers_are_read_as_the_original_reads_them() {
    for (word, hertz) in [
        ("440.5", 441),
        ("2.5", 3),
        ("0.5", 1),
        ("0", 440),
        ("0.49", 440),
        ("20000", 20000),
        ("1e3", 1000),
        ("1e", 1),
        ("0x1b8", 440),
        (" 300x", 300),
    ] {
        assert_eq!(note(&["-f", word]).hertz, hertz, "{word}");
    }
    for word in ["", "abc", "-1", "-0.4", "20000.4", "inf"] {
        assert!(matches!(line(&["-f", word]), Err(Stop::Usage(_))), "{word}");
    }
    for (word, length) in [
        ("010", 10),
        ("1.5", 1),
        ("+5", 5),
        ("5x", 5),
        ("300000", 300_000),
    ] {
        assert_eq!(note(&["-l", word]).length, length, "{word}");
    }
    for word in ["", "-1", "x", "300001", "99999999999"] {
        for option in ["-l", "-r", "-d", "-D"] {
            assert!(
                matches!(line(&[option, word]), Err(Stop::Usage(_))),
                "{word}"
            );
        }
    }
}

#[test]
fn each_note_starts_with_the_usual_values() {
    let read = line(&["-f1000", "-r", "2", "-D", "5", "-n", "-c", "-s", "--new"]).unwrap();
    let first = Note {
        hertz: 1000,
        count: 2,
        pause: 5,
        last_pause: true,
        ..Note::default()
    };
    let second = Note {
        copies: Copies::Lines,
        ..Note::default()
    };
    assert_eq!(read.notes, [first, second, Note::default()]);
    assert!(!note(&["-D", "5", "-d", "6"]).last_pause);
}

#[test]
fn the_first_of_help_version_and_error_counts() {
    assert_eq!(line(&["-h", "-Z"]), Err(Stop::Help));
    assert_eq!(line(&["-v", "--help"]), Err(Stop::Version));
    assert_eq!(line(&["-e", "a", "--device=b", "-h"]), Err(Stop::Twice));
    assert!(matches!(line(&["-Z", "-h"]), Err(Stop::Usage(_))));
    assert!(matches!(line(&["440"]), Err(Stop::Usage(_))));
}
