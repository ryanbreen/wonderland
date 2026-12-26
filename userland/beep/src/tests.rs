use crate::{
    notes::{parse, Copies, Line, Note, Stop, OPTIONS},
    player::{Failure, Player},
};
use std::{
    cell::Cell,
    ffi::OsString,
    io::{BufReader, Read, Result as Io},
};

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

/// /dev/null takes no tone, so nothing here makes a sound.
#[test]
fn a_system_without_a_speaker_says_so_or_rings_the_bell() {
    let open = |device, has_bell| {
        let devices = &["/dev/none", "/dev/null"];
        Player::first(device, devices, has_bell, false, false).map(|player| player.rings())
    };
    assert!(matches!(open(None, true), Ok(true)));
    assert!(
        matches!(open(None, false), Err(Failure::Device(e)) if e == "Could not open any device")
    );
    // The one that was asked for, or nothing.
    let none = Some("/dev/none".as_ref());
    assert!(matches!(open(none, true), Err(Failure::Device(_))));
}

/// Gives one piece at each read, and counts the tones when asked for one more.
struct Pieces<'a>(Vec<&'a [u8]>, &'a Cell<usize>, Vec<usize>);
impl Read for &mut Pieces<'_> {
    fn read(&mut self, buf: &mut [u8]) -> Io<usize> {
        self.2.push(self.1.get());
        match self.0.is_empty() {
            true => Ok(0),
            false => self.0.remove(0).read(buf),
        }
    }
}

/// A program may write without ending its lines, and wait.
#[test]
fn input_is_copied_and_played_as_it_comes() {
    // The tones that have played at each read.
    let copy = |copies, pieces: &[&'static [u8]]| {
        let tones = Cell::new(0);
        let mut input = Pieces(pieces.to_vec(), &tones, Vec::new());
        let mut out = Vec::new();
        let play = || {
            tones.set(tones.get() + 1);
            Ok::<_, Failure>(())
        };
        let done = crate::copy(BufReader::new(&mut input), &mut out, copies, play);
        assert!(done.is_ok());
        assert_eq!(out, pieces.concat());
        (input.2, tones.get())
    };
    let pieces: [&[u8]; 3] = [b"ab", b"c\nd\n", b"e"];
    assert_eq!(copy(Copies::Characters, &pieces), (vec![0, 2, 6, 7], 7));
    assert_eq!(copy(Copies::Lines, &pieces), (vec![0, 0, 2, 2], 3));
    assert_eq!(copy(Copies::Lines, &pieces[..2]), (vec![0, 0, 2], 2));
    assert_eq!(copy(Copies::Lines, &[]), (vec![0], 0));
}
