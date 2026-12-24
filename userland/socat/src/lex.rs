//! The words of an address, from the ADDRESS SPECIFICATIONS section of
//! socat(1): quotes, backslashes, and brackets keep the characters that
//! otherwise end a word.

/// Read one word from the start of INPUT up to a byte in ENDS, or to a
/// doubled `!`. Returns the word and what follows it, with the end still
/// there.
pub(super) fn word<'a>(input: &'a [u8], ends: &[u8]) -> (Vec<u8>, &'a [u8]) {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(&c) = input.get(at) {
        match c {
            _ if ends.contains(&c) => break,
            b'!' if ends.contains(&b',') && input[at..].starts_with(b"!!") => break,
            b'\\' => at += escaped(&input[at..], &mut out),
            b'"' | b'\'' => {
                at += 1;
                while let Some(&inner) = input.get(at).filter(|&&inner| inner != c) {
                    if inner == b'\\' {
                        at += escaped(&input[at..], &mut out);
                    } else {
                        out.push(inner);
                        at += 1;
                    }
                }
                at += 1;
            }
            b'(' | b'[' | b'{' => {
                at += bracket(&input[at..], &mut out);
            }
            _ => {
                out.push(c);
                at += 1;
            }
        }
    }
    (out, &input[at.min(input.len())..])
}

/// The character that a backslash stands before, and the bytes both take.
fn escaped(input: &[u8], out: &mut Vec<u8>) -> usize {
    let Some(&c) = input.get(1) else {
        out.push(b'\\');
        return 1;
    };
    out.push(match c {
        b'0' => 0,
        b'a' => 7,
        b'b' => 8,
        b't' => 9,
        b'n' => 10,
        b'v' => 11,
        b'f' => 12,
        b'r' => 13,
        b'e' => 27,
        c => c,
    });
    2
}

/// Copy a bracketed text with its brackets and quotes, and return its length.
fn bracket(input: &[u8], out: &mut Vec<u8>) -> usize {
    out.push(input[0]);
    let close = match input[0] {
        b'(' => b')',
        b'[' => b']',
        _ => b'}',
    };
    let mut at = 1;
    while let Some(&c) = input.get(at) {
        at += match c {
            b'(' | b'[' | b'{' => bracket(&input[at..], out),
            b'\\' => escaped(&input[at..], out),
            _ => {
                out.push(c);
                1
            }
        };
        if c == close {
            break;
        }
    }
    at
}

/// The arguments of the command line of EXEC.
pub(super) fn arguments(mut line: &[u8]) -> Vec<Vec<u8>> {
    let mut words = Vec::new();
    loop {
        line = line.trim_ascii_start();
        if line.is_empty() {
            return words;
        }
        let (word, rest) = word(line, b" ");
        words.push(word);
        line = rest;
    }
}

#[cfg(test)]
mod tests {
    use super::{arguments, word};

    // The answers of socat 1.8.0.3 to these command lines.
    #[test]
    fn quotes_and_brackets_keep_their_contents() {
        let split = |line: &str| {
            arguments(line.as_bytes())
                .iter()
                .map(|w| String::from_utf8(w.clone()).unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(split("a  \"b  c\" d"), ["a", "b  c", "d"]);
        assert_eq!(split("a\\ b '' c"), ["a b", "", "c"]);
        assert_eq!(split("(c 'd\\,) x)y"), ["(c 'd,)", "x)y"]);
        let (name, rest) = word(b"'a,b'\\:c(d,e),raw", b":,");
        assert_eq!((&name[..], rest), (&b"a,b:c(d,e)"[..], &b",raw"[..]));
        let (name, rest) = word(b"a!b!!STDOUT", b":,");
        assert_eq!((&name[..], rest), (&b"a!b"[..], &b"!!STDOUT"[..]));
    }
}
