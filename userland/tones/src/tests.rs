use crate::notes::{parse, Line, Note, Stop, OPTIONS};
use std::ffi::OsString;

fn line(words: &[&str]) -> Result<Line, Stop> {
    parse(&words.iter().map(OsString::from).collect::<Vec<_>>())
}

fn notes(words: &[&str]) -> Vec<(f64, u32, f64)> {
    let notes = line(words).unwrap().notes;
    let shown = |note: Note| (note.hertz, note.milliseconds, note.percent);
    notes.into_iter().map(shown).collect()
}

#[test]
fn the_help_names_every_option() {
    let missing = bu_opt::unlisted(&OPTIONS, crate::HELP);
    assert!(missing.is_empty(), "{missing:?}");
}

#[test]
fn a_note_is_like_the_last_one_until_an_option_says_otherwise() {
    let words = "-l 150 -p 523.25 -n --pitch=659 -L 0 -n -L 50 -l 300 -p 784";
    let words: Vec<&str> = words.split(' ').collect();
    assert_eq!(
        notes(&words),
        [(523.25, 150, 25.0), (659.0, 150, 0.0), (784.0, 300, 50.0)]
    );
    assert_eq!(notes(&["-n", "-p", "880"])[0], (440.0, 1000, 25.0));
}

/// Without a pitch it is the scale, in the length and the loudness asked for.
#[test]
fn the_scale_takes_a_length_and_a_loudness() {
    assert_eq!(notes(&[])[6], (783.99, 600, 25.0));
    let quick = notes(&["-l", "50", "-L", "10"]);
    assert_eq!(quick.len(), 7);
    assert!(quick.iter().all(|note| (note.1, note.2) == (50, 10.0)));
}

#[test]
fn a_note_has_its_length_pitch_and_loudness() {
    // More than fits in 32 bits, when counted before it is divided.
    let long = Note {
        milliseconds: 90_000,
        ..Note::default()
    };
    assert_eq!(long.frames().count(), 4_320_000);

    let note = Note {
        percent: 100.0,
        ..Note::default()
    };
    let samples: Vec<i16> = note.frames().collect();
    assert_eq!(samples.len(), 48_000);
    assert_eq!(samples.iter().max(), Some(&i16::MAX));
    let rises = samples.windows(2).filter(|two| two[0] < 0 && two[1] >= 0);
    assert_eq!(rises.count(), 439);
    // No click at either end.
    assert!(samples[..10]
        .iter()
        .chain(&samples[47_990..])
        .all(|s| s.abs() < 2_000));

    let silence = Note {
        percent: 0.0,
        ..Note::default()
    };
    assert!(silence.frames().all(|sample| sample == 0));
}
