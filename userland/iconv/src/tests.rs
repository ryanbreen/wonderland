use super::*;

#[test]
fn split_surrogate_and_illegal_byte() {
    let mut source = vec![0; (1 << 16) - 2];
    source.extend([0x3d, 0xd8, 0x03, 0xde, 0xff, 0xdf]);
    let mut result = Vec::new();
    let mut cv = Converter::new("UTF-16LE", "UTF-8").unwrap();
    let err = cv.convert(&source[..], &mut result).unwrap_err();
    assert_eq!(err.to_string(), "illegal input sequence at position 65538");
    assert_eq!(&result[(1 << 15) - 1..], "😃".as_bytes());
}

#[test]
fn latin9_and_windows_have_distinct_euro_positions() {
    let mut cv = Converter::new("windows-1252", "ISO8859-15").unwrap();
    let mut result = Vec::new();
    cv.discard = true;
    cv.convert(&[0x80, 0x81, 0xc0][..], &mut result).unwrap();
    assert_eq!(result, [0xa4, 0xc0]);
}

#[test]
fn a_mark_sets_the_order_of_its_file() {
    let mut cv = Converter::new("UTF-16", "UTF-8").unwrap();
    let mut result = Vec::new();
    // The one without a mark has the order of the one before it.
    for file in [b"\xfe\xff\0a", b"\xff\xfeb\0", b"\xfe\xff\0c", b"\0d\0e"] {
        cv.convert(&file[..], &mut result).unwrap();
    }
    assert_eq!(result, b"abcde");
}

/// Input that comes only once the output so far has a text.
struct Waiting<'a>(&'a std::cell::RefCell<Vec<u8>>, Vec<(&'a str, &'a str)>);
impl Read for Waiting<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.1.is_empty() {
            return Ok(0);
        }
        let (wanted, next) = self.1.remove(0);
        assert_eq!(self.0.borrow()[..], *wanted.as_bytes());
        buf[..next.len()].copy_from_slice(next.as_bytes());
        Ok(next.len())
    }
}
struct Seen<'a>(&'a std::cell::RefCell<Vec<u8>>);
impl Write for Seen<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().write(data)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_replaced_character_does_not_wait_for_more_input() {
    let seen = Default::default();
    let input = Waiting(&seen, vec![("", "caf\u{e9}\n"), ("caf?\n", "\u{e9}")]);
    let mut cv = Converter::new("UTF-8", "ASCII").unwrap();
    cv.translit = Some(Rc::new(Translit::BuiltIn { c_locale: true }));
    cv.convert(input, &mut Seen(&seen)).unwrap();
    assert_eq!(seen.borrow()[..], *b"caf?\n?");
}

#[test]
fn a_mark_in_the_next_read_joins_its_letter() {
    let mut cv = Converter::new("CP1258", "UTF-8").unwrap();
    let mut result = Vec::new();
    let input = [&b"a"[..], b"\xecb", b"a"].map(io::Cursor::new);
    let [first, second, third] = input;
    cv.convert(first.chain(second).chain(third), &mut result)
        .unwrap();
    assert_eq!(result, "\u{e1}ba".as_bytes());
}

/// A character of UTF-7 can go on in the next file, and what is not whole at the end of
/// the last one is lost.
#[test]
fn a_cut_character_of_utf_7() {
    for (parts, text, is_cut) in [
        (&["a+AK"][..], "a", true),
        (&["a+AKMA"], "a\u{a3}", true),
        (&["a+2D0"], "a", true),
        (&["a+AKM"], "a\u{a3}", false),
        (&["a+AK", "M-b"], "a\u{a3}b", false),
    ] {
        let mut cv = Converter::new("UTF-7", "UTF-8").unwrap();
        let mut result = Vec::new();
        for part in parts {
            cv.convert(part.as_bytes(), &mut result).unwrap();
        }
        assert_eq!(String::from_utf8(result).unwrap(), text);
        assert_eq!(cv.from.is_cut(), is_cut, "{parts:?}");
    }
}

#[test]
fn a_result_that_does_not_fit_is_kept() {
    let result = aside(|out| out.write_all(b"whole")).unwrap();
    let path = result.path().to_owned();
    // A file that is open for reading alone refuses it, as a full disk would.
    let error = replace(File::open(&path).unwrap(), result).unwrap_err();
    assert!(error.to_string().starts_with(WRITING));
    assert_eq!(std::fs::read(&path).unwrap(), b"whole");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn the_tables_give_what_each_step_gives() {
    // The last ones have what is written for them in one table, at the same places.
    let far = (0x1f5f0..0x1f650).chain([0x20000, 0x20400, 0xe0041, 0x10ffff, 0x20000]);
    let text: String = (1..0x3100).chain(far).filter_map(char::from_u32).collect();
    let one_by_one = |cv: &mut Converter, source: &[u8]| {
        let mut result = Vec::new();
        cv.discard = true;
        cv.convert(source, &mut result).unwrap();
        (result, cv.discarded)
    };
    for name in [
        "UTF-8", "UTF-16BE", "UCS-4LE", "KOI8-R", "IBM037", "T.61", "SJIS", "GB18030",
    ] {
        for mode in ["", "//TRANSLIT"] {
            let (there, back) = (format!("{name}{mode}"), format!("UTF-8{mode}"));
            let mut source = text.clone().into_bytes();
            source.extend(b"\xed\xa0\x80\xffz\xc0\x80\xf4\x90\x80\x80\xf0\x9f\x98a\xe2\x82");
            source.extend("z".repeat(5000).bytes().chain(*b"\xf5\xffz"));
            for (from, to) in [("UTF-8", &there[..]), (name, &back)] {
                let mut slow = Converter::new(from, to).unwrap();
                slow.bulk = None;
                let mut fast = Converter::new(from, to).unwrap();
                assert!(fast.bulk.is_some());
                let expected = one_by_one(&mut slow, &source);
                assert!(expected == one_by_one(&mut fast, &source), "{from} to {to}");
                source = expected.0;
            }
        }
    }
}
