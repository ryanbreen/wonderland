//! The options in front of a key: in a file of authorized keys (sshd(8)), and in one of allowed
//! signers (ssh-keygen(1)).

type Pair = (Vec<u8>, Option<Vec<u8>>);
/// NAME and NAME="VALUE", with commas between. A quote in a value has a backslash. An error says
/// what is wrong, in the words of the original.
pub fn options(text: &[u8]) -> Result<Vec<Pair>, &'static str> {
    const UNKNOWN: &str = "unknown key option";
    let mut found = Vec::new();
    let mut rest = text;
    loop {
        let end = rest
            .iter()
            .position(|b| b"=,".contains(b))
            .unwrap_or(rest.len());
        let name = rest[..end].to_vec();
        if rest.is_empty() {
            return Err("unexpected end-of-options");
        }
        if name.is_empty() {
            return Err(UNKNOWN);
        }
        rest = &rest[end..];
        let mut value = None;
        if let Some(quoted) = rest.strip_prefix(b"=") {
            let quoted = quoted.strip_prefix(b"\"").ok_or("missing start quote")?;
            let mut bytes = Vec::new();
            let mut at = 0;
            loop {
                match quoted.get(at).ok_or("missing end quote")? {
                    b'\\' if quoted.get(at + 1) == Some(&b'"') => {
                        bytes.push(b'"');
                        at += 1;
                    }
                    b'"' => break,
                    byte => bytes.push(*byte),
                }
                at += 1;
            }
            value = Some(bytes);
            rest = &quoted[at + 1..];
        }
        found.push((name, value));
        match rest {
            [] => return Ok(found),
            [b',', more @ ..] => rest = more,
            _ => return Err(UNKNOWN),
        }
    }
}
/// Where the options of a line end: at the first space outside of quotes.
pub fn split(line: &[u8]) -> (&[u8], &[u8]) {
    let mut quoted = false;
    let mut before = 0;
    let end = line.iter().position(|b| {
        if *b == b'"' && before != b'\\' {
            quoted = !quoted;
        }
        before = *b;
        !quoted && b.is_ascii_whitespace()
    });
    line.split_at(end.unwrap_or(line.len()))
}

#[test]
fn options_end_at_a_space_outside_of_quotes() {
    let line = br#"command="a \" b",pty ssh-ed25519 AAAA x"#;
    let (options, rest) = split(line);
    assert_eq!(options, br#"command="a \" b",pty"#);
    assert_eq!(rest, b" ssh-ed25519 AAAA x");
}
