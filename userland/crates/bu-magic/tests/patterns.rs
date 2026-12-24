//! Pattern files, through the interface that file uses.
use bu_magic::{
    patterns::{compile, search, Bounds, Found, Options, Patterns},
    Input,
};

fn parse(text: &str) -> (Patterns, bool, Vec<String>) {
    let mut warnings = Vec::new();
    let files = vec![(b"m".to_vec(), text.as_bytes().to_vec())];
    let (patterns, result) = Patterns::parse(files, &mut |warning| warnings.push(warning));
    (patterns, result.is_ok(), warnings)
}

fn answer(text: &str, file: &[u8], bounds: Bounds) -> Result<String, String> {
    let input = Input {
        head: file,
        size: Some(file.len() as u64),
        read_at: None,
        executable: false,
    };
    answer_for(text, &input, bounds)
}

fn answer_for(text: &str, input: &Input, bounds: Bounds) -> Result<String, String> {
    let (patterns, sound, warnings) = parse(text);
    assert!(sound, "{warnings:?}");
    let options = Options {
        wanted: |found: &Found| found.said,
        all: false,
        kinds: false,
        readable: false,
        raw: false,
        bounds,
        trace: None,
    };
    let text = |bytes| String::from_utf8_lossy(bytes).into_owned();
    match search(&[patterns], input, None, &options) {
        Ok(found) => Ok(found
            .first()
            .map_or(String::new(), |f| text(&f.description))),
        Err(problem) => Err(text(&problem)),
    }
}

#[test]
fn lines_say_what_they_read() {
    let rules =
        "0 string AB pair\n>2 beshort >1 \\b, %d\n>>4 byte 9 deep\n>(4.b-1) byte x at %#x\n";
    let say = |file: &[u8]| answer(rules, file, Bounds::default());
    assert_eq!(say(b"AB\x01\x02\x04"), Ok("pair, 258 at 0x2".into()));
    assert_eq!(say(b"AB\0\x02\x09"), Ok("pair, 2 deep".into()));
    // A field past the end is no match, and no error.
    assert_eq!(say(b"AB"), Ok("pair".into()));
    assert_eq!(say(b"BA\x01\x02\x04"), Ok(String::new()));
}

#[test]
fn endless_calls_stop() {
    let bounds = Bounds {
        indirect: 5,
        named: 7,
        regex: 10,
    };
    let own = "0 string A a\n>1 use loop\n0 name loop\n>1 use loop\n";
    let problem = answer(own, &[b'A'; 40], bounds).unwrap_err();
    assert!(problem.contains("name use count (7) exceeded"), "{problem}");
    let again = "0 string A a\n>1 indirect x\n";
    let problem = answer(again, &[b'A'; 40], bounds).unwrap_err();
    assert!(problem.contains("more than 5 indirect tests"), "{problem}");
}

#[test]
fn offsets_out_of_range_do_not_match() {
    let far = u64::MAX;
    let rules = format!(
        "0 byte x start\n>(0.Q) byte x a\n>(0.Q+{far}) byte x b\n>(0.q*2) byte x c\n>&{far} byte x d\n>-9000 byte x e\n>0 search/{far} zz f\n"
    );
    let say = |file: &[u8]| answer(&rules, file, Bounds::default());
    assert_eq!(say(&[0xff; 16]), Ok("start d".into()));
    assert_eq!(say(&[0x7f; 16]), Ok("start d".into()));
}

#[test]
fn only_the_end_is_read_past_the_limit() {
    let file: Vec<u8> = (0..5000u32).map(|n| n as u8).collect();
    let reads = std::cell::RefCell::new(Vec::new());
    let read_at = |offset: u64, buffer: &mut [u8]| {
        reads.borrow_mut().push((offset, buffer.len()));
        buffer.copy_from_slice(&file[offset as usize..][..buffer.len()]);
        Ok(())
    };
    let input = |size| Input {
        head: &file[..64],
        size,
        read_at: Some(&read_at),
        executable: false,
    };
    let say = |rules: &str, size| answer_for(rules, &input(size), Bounds::default());
    let far =
        "0 byte 0 start\n>64 byte x a\n>4096 string x b\n>(63.b+4000) byte x c\n>60 belong x %x\n";
    assert_eq!(say(far, Some(5000)), Ok("start 3c3d3e3f".into()));
    assert_eq!(*reads.borrow(), []);
    let near = "0 byte 0 start\n>-2 beshort x %x\n>-1 byte x %d\n>-64 byte x %d\n>-65 byte x a\n";
    assert_eq!(say(near, Some(5000)), Ok("start ffff8687 -121 72".into()));
    assert_eq!(*reads.borrow(), [(4936, 64)]);
    // A stream has no end to count from.
    assert_eq!(say(near, None), Ok("start".into()));
}

#[test]
fn wrong_lines_are_named() {
    let (_, sound, warnings) = parse("0 string A fine\n0 byte 300 x\n0 byte x %s\n0 name\n");
    assert!(!sound);
    let starts: Vec<_> = warnings.iter().map(|w| &w[..5]).collect();
    assert_eq!(starts, ["m, 2:", "m, 3:", "m, 4:"]);
}

#[test]
fn compiled_patterns_are_the_same_patterns() {
    let text = "# note\n\n0 string A a\n!:mime a/b\n\n0 string AB longer\n";
    let written = compile(&[(b"m".to_vec(), text.as_bytes().to_vec())]);
    let list = |text: &str| {
        let mut out = Vec::new();
        parse(text).0.list(0, &mut out).unwrap();
        let out = String::from_utf8(out).unwrap();
        let lines = out.lines().map(|line| match line.split_once(['@', ':']) {
            Some((strength, rest)) => {
                let said = rest.trim_start_matches(|c: char| c.is_ascii_digit());
                format!("{strength} {said}")
            }
            None => line.into(),
        });
        lines.collect::<Vec<_>>()
    };
    assert_eq!(list(text), list(std::str::from_utf8(&written).unwrap()));
}
