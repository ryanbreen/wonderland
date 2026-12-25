#[path = "../../crates/bu-man/tests/host/mod.rs"]
mod host;
use host::Host;

const BIN: &str = env!("CARGO_BIN_EXE_manconv");

#[test]
fn conventions() {
    let host = Host::new("manconv");
    host.conventions(BIN, "manconv");
    assert_eq!(host.run(BIN, &[]).0, 1);
    assert_eq!(host.run(BIN, &["-t", "UTF-8", "a", "b"]).0, 1);
}

#[test]
fn an_unknown_set_writes_nothing() {
    let host = Host::new("manconv-unknown");
    for args in [
        ["-f", "UTF-8", "-t", "nosuch"],
        ["-f", "nosuch", "-t", "UTF-8"],
    ] {
        let (status, out, err) = host.with(BIN, &args, &[], b"text\n");
        assert_eq!((status, out.as_str()), (2, ""));
        assert!(err.starts_with("manconv: iconv_open ("), "{err}");
    }
}

/// The set is chosen for the whole page, however far in the other one shows.
#[test]
fn a_long_page() {
    let host = Host::new("manconv-long");
    let mut text = b"some text with ascii only\n".repeat(8000);
    text.extend_from_slice(b"caf\xe9\n");
    let args = ["-f", "UTF-8:ISO-8859-1", "-t", "UTF-8"];
    let (status, out, _) = host.with(BIN, &args, &[], &text);
    assert_eq!((status, out.len()), (0, text.len() + 1));
    assert!(out.ends_with("only\ncaf\u{e9}\n"));
}

/// In Shift_JIS the byte of a backslash is a yen sign, and in a page it starts an
/// escape all the same.
#[test]
fn escapes_in_japanese_pages() {
    let host = Host::new("manconv-japanese");
    let page = b"'\\\" -*- coding: Shift_JIS -*-\nfoo \\- \x95\\ ~\n";
    let (status, out, _) = host.with(BIN, &["-t", "UTF-8"], &[], page);
    let wanted = "'\\\" -*- coding: UTF-8 -*-\nfoo \\- \u{8868} ~\n";
    assert_eq!((status, out.as_str()), (0, wanted));
    // So a yen sign cannot become that byte.
    let (status, out, _) = host.with(BIN, &["-t", "EUC-JP"], &[], "\u{a5}5\n".as_bytes());
    assert_eq!((status, out.as_str()), (0, "JPY5\n"));
    // ISO-2022-JP has both, and its escape sequences say which is meant.
    let shifted = "foo \\- \u{1b}(J\\5~\u{1b}(B\n";
    let text = "foo \\- \u{a5}5\u{203e}\n";
    for (from, to, page, wanted) in [
        ("ISO-2022-JP", "UTF-8", shifted, text),
        ("UTF-8", "ISO-2022-JP", text, shifted),
    ] {
        let (status, out, _) = host.with(BIN, &["-f", from, "-t", to], &[], page.as_bytes());
        assert_eq!((status, out.as_str()), (0, wanted));
    }
}

/// The declaration of a page in UTF-16 shows once the page is decoded.
#[test]
fn a_declaration_in_utf_16() {
    let host = Host::new("manconv-wide");
    let page: Vec<u8> = "'\\\" -*- coding: UTF-16LE -*-\nx\n"
        .bytes()
        .flat_map(|b| [b, 0])
        .collect();
    let args = ["-f", "UTF-16LE", "-t", "UTF-8"];
    let (status, out, _) = host.with(BIN, &args, &[], &page);
    let wanted = "'\\\" -*- coding: UTF-8 -*-\nx\n";
    assert_eq!((status, out.as_str()), (0, wanted));
}

/// The mark says the order, and is no part of the page.
#[test]
fn a_page_in_utf_16_and_back() {
    let host = Host::new("manconv-mark");
    let page = "'\\\" -*- coding: UTF-8 -*-\nx \\- caf\u{e9}\n";
    let wide: Vec<u16> = page.replace("UTF-8", "UTF-16").encode_utf16().collect();
    let marked = || [0xfeff].into_iter().chain(wide.iter().copied());
    let little: Vec<u8> = marked().flat_map(u16::to_le_bytes).collect();
    let big: Vec<u8> = marked().flat_map(u16::to_be_bytes).collect();
    for text in [little, big] {
        let (status, out, _) = host.with(BIN, &["-f", "UTF-16", "-t", "UTF-8"], &[], &text);
        assert_eq!((status, out.as_str()), (0, page));
    }
}

/// A set does not fit a page that ends inside one of its characters.
#[test]
fn a_page_that_is_not_utf_7() {
    let host = Host::new("manconv-cut");
    let args = ["-f", "UTF-7:UTF-8", "-t", "UTF-8"];
    let (status, out, _) = host.with(BIN, &args, &[], b"abc+2D0");
    assert_eq!((status, out.as_str()), (0, "abc+2D0"));
    let (status, _, err) = host.with(BIN, &["-f", "UTF-7", "-t", "UTF-8"], &[], b"abc+AK");
    assert_ne!(status, 0);
    assert!(err.contains("incomplete character"), "{err}");
}
