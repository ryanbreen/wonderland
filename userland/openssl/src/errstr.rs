//! What the number of an error of the original means, as other programs put it into their logs.
use super::{
    args::{Args, Asked, Rest},
    files::Out,
    Fault, Result,
};
use std::ffi::OsString;

/// Behind [NUMBER NAME] of each part of the library its reasons: the number in hexadecimal and the
/// text. Part 0 has those of every part.
const ERRORS: &str = include_str!("errors.txt");
/// Set in the number of an error of the system.
const SYSTEM: u64 = 0x8000_0000;

fn part(number: u64) -> impl Iterator<Item = &'static str> {
    let head = format!("[{number}");
    let mut lines = ERRORS.lines();
    // The first line that is given is the name of the part.
    let is_head = move |own: &&str| own.split(' ').next() == Some(&head[..]);
    let first = lines.find(is_head);
    let rest = lines.take_while(|own| !own.starts_with('['));
    first.into_iter().chain(rest)
}
fn reason(library: u64, number: u64) -> Option<&'static str> {
    part(library).skip(1).find_map(|own| {
        let (code, text) = own.split_once(' ')?;
        (u64::from_str_radix(code, 16) == Ok(number)).then_some(text)
    })
}
/// The number of an error by the number of its part and its reason.
pub fn number_of(library: u64, text: &str) -> Option<u64> {
    let own = part(library).skip(1).filter_map(|own| own.split_once(' '));
    let mut own = own.filter(|own| own.1 == text);
    let code = u64::from_str_radix(own.next()?.0, 16).ok()?;
    Some(library << 23 | code)
}
fn meaning(code: u64) -> String {
    // Beside the reason stand marks: for one of every part, and for a grave one.
    let bare = |own: u64| own & !0x7c_0000;
    let (name, text) = if code & SYSTEM != 0 {
        let number = code & (SYSTEM - 1);
        let text = match i32::try_from(number) {
            Ok(0) => Some("Success"),
            Ok(own) => bu_sys::errno::words(own),
            Err(_) => None,
        };
        let text = text.map_or_else(|| format!("reason({})", bare(number)), Into::into);
        ("system library".to_string(), text)
    } else {
        let (library, number) = (code >> 23 & 0xff, code & 0x7f_ffff);
        let name = part(library).next();
        let name = name.and_then(|own| Some(own.split_once(' ')?.1));
        let text = match number {
            0 => name,
            _ => reason(library, number).or_else(|| reason(0, number)),
        };
        (
            name.map_or_else(|| format!("lib({library})"), Into::into),
            text.map_or_else(|| format!("reason({})", bare(number)), Into::into),
        )
    };
    format!("error:{code:08X}:{name}::{text}")
}
/// The number that a word begins with, in hexadecimal. The largest one stands for larger ones.
fn number(word: &str) -> Option<u64> {
    let word = word.trim_start();
    let word = word.strip_prefix('+').unwrap_or(word);
    let digits = |own: &str| {
        own.len()
            - own
                .trim_start_matches(|c: char| c.is_ascii_hexdigit())
                .len()
    };
    let less = word.strip_prefix("0x").or(word.strip_prefix("0X"));
    let word = less.filter(|own| digits(own) > 0).unwrap_or(word);
    let size = digits(word);
    (size > 0).then(|| u64::from_str_radix(&word[..size], 16).unwrap_or(u64::MAX))
}
pub fn main(args: &[OsString]) -> Result<()> {
    let own = match Args::read("errstr", &[], Rest::None, usize::MAX, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about =
                "Say what the numbers of errors mean, which are the digits behind \"error:\".";
            return super::help("errstr NUMBER...", about, &[]);
        }
    };
    let mut out = Out::standard();
    let mut bad = false;
    for word in &own.rest {
        match number(&word.to_string_lossy()) {
            Some(own) => out.line(meaning(own)),
            None => bad = true,
        }
    }
    out.close()?;
    match bad {
        true => Err(Fault {
            status: 1,
            text: String::new(),
        }),
        false => Ok(()),
    }
}

#[test]
fn numbers_and_their_marks() {
    for (word, code) in [
        ("0200008A", Some(0x0200_008a)),
        (" +0x2", Some(2)),
        ("0x", Some(0)),
        ("8azz", Some(0x8a)),
        ("fffffffffffffffffff", Some(u64::MAX)),
        ("", None),
        ("zz", None),
    ] {
        assert_eq!(number(word), code, "{word}");
    }
    for own in ERRORS.lines().filter(|own| !own.starts_with('[')) {
        let (code, text) = own.split_once(' ').unwrap();
        assert!(
            u64::from_str_radix(code, 16).is_ok() && !text.is_empty(),
            "{own}"
        );
    }
}
