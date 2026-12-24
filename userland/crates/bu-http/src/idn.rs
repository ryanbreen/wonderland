//! Names of hosts in other letters than those of ASCII, as DNS spells them
//! (RFC 5890, with the Punycode of RFC 3492). The letters become small, but
//! nothing composes them: "é" has to be one character.

/// The name for DNS, or None when it is not UTF-8 or too long.
pub fn ascii(name: &[u8]) -> Option<Vec<u8>> {
    if name.is_ascii() {
        return Some(name.to_vec());
    }
    let name = std::str::from_utf8(name).ok()?.to_lowercase();
    // These count as dots too (RFC 3490 section 3.1).
    let labels = name.split(['.', '\u{3002}', '\u{ff0e}', '\u{ff61}']);
    let labels = labels.map(|label| {
        if label.is_ascii() {
            return Some(label.to_owned());
        }
        // Each character takes a letter or more, and to spell a long label takes
        // the square of its length.
        if label.chars().nth(63).is_some() {
            return None;
        }
        let label = format!("xn--{}", punycode(label)?);
        (label.len() < 64).then_some(label)
    });
    Some(labels.collect::<Option<Vec<_>>>()?.join(".").into_bytes())
}

/// RFC 3492 section 6.3, with the numbers of section 5.
fn punycode(label: &str) -> Option<String> {
    const BASE: u32 = 36;
    const LEAST: u32 = 1;
    const MOST: u32 = 26;
    // The letters are the first 26 digits, and 0 to 9 follow them.
    let digit = |n: u32| match n as u8 {
        n @ 0..26 => char::from(b'a' + n),
        n => char::from(b'0' + n - 26),
    };
    let mut out: String = label.chars().filter(char::is_ascii).collect();
    let basic = out.len() as u32;
    if basic > 0 {
        out.push('-');
    }
    let count = u32::try_from(label.chars().count()).ok()?;
    let (mut n, mut delta, mut bias, mut done) = (128_u32, 0_u32, 72_u32, basic);
    while done < count {
        let next = label.chars().map(u32::from).filter(|c| *c >= n).min()?;
        delta = delta.checked_add((next - n).checked_mul(done + 1)?)?;
        n = next;
        for c in label.chars().map(u32::from) {
            if c < n {
                delta = delta.checked_add(1)?;
            }
            if c != n {
                continue;
            }
            let (mut q, mut k) = (delta, BASE);
            loop {
                let t = k.saturating_sub(bias).clamp(LEAST, MOST);
                if q < t {
                    break;
                }
                out.push(digit(t + (q - t) % (BASE - t)));
                q = (q - t) / (BASE - t);
                k += BASE;
            }
            out.push(digit(q));
            // Section 6.1.
            delta /= if done == basic { 700 } else { 2 };
            delta += delta / (done + 1);
            let mut steps = 0;
            while delta > (BASE - LEAST) * MOST / 2 {
                delta /= BASE - LEAST;
                steps += BASE;
            }
            bias = steps + (BASE - LEAST + 1) * delta / (delta + 38);
            delta = 0;
            done += 1;
        }
        delta = delta.checked_add(1)?;
        n += 1;
    }
    Some(out)
}

#[test]
fn published_names() {
    // The samples of RFC 3492 section 7.1 with their marks, in small letters.
    for (name, want) in [
        ("example.test", "example.test"),
        ("\u{e9}.test", "xn--9ca.test"),
        ("B\u{fc}cher.test", "xn--bcher-kva.test"),
        (
            "porqu\u{e9}nopuedensimplementehablarenespa\u{f1}ol",
            "xn--porqunopuedensimplementehablarenespaol-fmd56a",
        ),
        (
            "\u{4ed6}\u{4eec}\u{4e3a}\u{4ec0}\u{4e48}\u{4e0d}\u{8bf4}\u{4e2d}\u{6587}",
            "xn--ihqwcrb4cv8a8dqg056pqjye",
        ),
        (
            "3\u{5e74}b\u{7d44}\u{91d1}\u{516b}\u{5148}\u{751f}",
            "xn--3b-ww4c5e180e575a65lsy2b",
        ),
    ] {
        let found = ascii(name.as_bytes()).unwrap();
        assert_eq!(String::from_utf8(found).unwrap(), want);
    }
    assert!(ascii(b"\xff.test").is_none());
    assert!(ascii("\u{e9}".repeat(200).as_bytes()).is_none());
    // The time does not grow with the square of the length.
    let long: String = ('\u{4e00}'..'\u{9e00}').cycle().take(1 << 20).collect();
    assert!(ascii(long.as_bytes()).is_none());
}
