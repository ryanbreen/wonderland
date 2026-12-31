//! What is said around a login to a server of mail: the commands of its clients, the answer of the
//! server that knows the users, and the talk with the server that gets the client. RFC 3501 has
//! IMAP, RFC 1939, RFC 2449, and RFC 5034 have POP3, and RFC 5321 and RFC 4954 have SMTP.
use crate::conf::Mailing;

/// A command of a client.
#[derive(Debug, Default, PartialEq)]
pub struct Command {
    /// What the answer to a command of IMAP begins with.
    pub tag: Vec<u8>,
    /// Its name in capital letters. A line without a sense has none.
    pub name: Vec<u8>,
    pub words: Vec<Vec<u8>>,
    /// All that is behind the name.
    pub rest: Vec<u8>,
    /// The line of a command of SMTP or POP3, without its end.
    pub line: Vec<u8>,
}
#[derive(Debug, PartialEq)]
pub enum Read {
    /// The rest is not here yet. So many texts were announced whose sender waits for a word.
    Part(usize),
    /// A command, and how many bytes it has.
    Whole(Command, usize),
}

/// The most words of a command that count.
const WORDS: usize = 8;
/// The longest tag.
const TAG: usize = 32;

/// The first line, without its end, and where the next one begins.
pub fn line(input: &[u8]) -> Option<(&[u8], usize)> {
    let end = input.iter().position(|byte| *byte == b'\n')?;
    let line = &input[..end];
    Some((line.strip_suffix(b"\r").unwrap_or(line), end + 1))
}
/// Whether nothing in it could end a line, or be taken for something else, on its way to others.
pub fn is_clean(text: &[u8]) -> bool {
    !text
        .iter()
        .any(|byte| matches!(byte, 0..=8 | 10..=31 | 127))
}

/// The first command of a client, of which no more than SIZE bytes are taken.
pub fn read(kind: Mailing, input: &[u8], size: usize) -> Read {
    match kind {
        Mailing::Imap => imap(input, size),
        Mailing::Pop3 | Mailing::Smtp => match line(input) {
            None => Read::Part(0),
            Some((line, used)) => Read::Whole(of_line(line), used),
        },
    }
}
fn of_line(line: &[u8]) -> Command {
    let own = Command {
        line: line.into(),
        ..Command::default()
    };
    if !is_clean(line) {
        return own;
    }
    let mut words = line.splitn(2, |byte| *byte == b' ');
    let name = words.next().unwrap_or_default().to_ascii_uppercase();
    let rest = words.next().unwrap_or_default();
    let start = rest.iter().position(|byte| *byte != b' ');
    let words = rest.split(|byte| *byte == b' ');
    let words = words.filter(|word| !word.is_empty()).take(WORDS + 1);
    Command {
        name,
        words: words.map(<[u8]>::to_vec).collect(),
        rest: start.map_or_else(Vec::new, |start| rest[start..].into()),
        ..own
    }
}
/// A command of IMAP, whose words can have quotes, or come as a size and so many bytes.
fn imap(input: &[u8], size: usize) -> Read {
    let Some((first, after)) = line(input) else {
        return Read::Part(0);
    };
    let nothing = |tag: &[u8], used: usize| {
        let command = Command {
            tag: tag.into(),
            ..Command::default()
        };
        Read::Whole(command, used)
    };
    let end = first.iter().position(|byte| *byte == b' ');
    let tag = end.map_or(first, |end| &first[..end]);
    let is_sign = |byte: &u8| byte.is_ascii_alphanumeric() || b"-._".contains(byte);
    if end.is_none() || tag.is_empty() || tag.len() > TAG || !tag.iter().all(is_sign) {
        return nothing(b"*", after);
    }
    let mut words: Vec<Vec<u8>> = Vec::new();
    let (mut at, mut texts) = (tag.len(), 0);
    loop {
        let rest = &input[at..];
        let Some((line, used)) = line(rest) else {
            return Read::Part(texts);
        };
        let Some(start) = line.iter().position(|byte| *byte != b' ') else {
            at += used;
            break;
        };
        if words.len() > WORDS {
            return nothing(tag, at + used);
        }
        let line = &line[start..];
        at += start;
        match line[0] {
            b'"' => {
                let mut word = Vec::new();
                let mut bytes = line.iter().enumerate().skip(1);
                let mut end = None;
                while let Some((place, byte)) = bytes.next() {
                    match byte {
                        b'"' => {
                            end = Some(place + 1);
                            break;
                        }
                        b'\\' => word.extend(bytes.next().map(|own| *own.1)),
                        byte => word.push(*byte),
                    }
                }
                let Some(end) = end else {
                    return nothing(tag, at - start + used);
                };
                words.push(word);
                at += end;
            }
            b'{' => {
                let digits = line[1..].strip_suffix(b"}");
                let waits = digits.is_some_and(|digits| !digits.ends_with(b"+"));
                let digits = digits.map(|own| own.strip_suffix(b"+").unwrap_or(own));
                let digits = digits.and_then(|own| std::str::from_utf8(own).ok());
                let digits = digits.filter(|own| own.bytes().all(|byte| byte.is_ascii_digit()));
                let count: Option<usize> = digits.and_then(|digits| digits.parse().ok());
                let next = at - start + used;
                let Some(count) = count.filter(|count| *count <= size) else {
                    return nothing(tag, next);
                };
                texts += usize::from(waits);
                let Some(word) = input[next..].get(..count) else {
                    return Read::Part(texts);
                };
                words.push(word.into());
                at = next + count;
            }
            _ => {
                let end = line.iter().position(|byte| *byte == b' ');
                let word = &line[..end.unwrap_or(line.len())];
                words.push(word.into());
                at += word.len();
            }
        }
    }
    let name = match words.is_empty() {
        true => Vec::new(),
        false => words.remove(0).to_ascii_uppercase(),
    };
    Read::Whole(
        Command {
            tag: tag.into(),
            name,
            words,
            ..Command::default()
        },
        at,
    )
}

/// What the server that knows the users says of one.
#[derive(Debug, Default, PartialEq)]
pub struct Verdict {
    pub status: Option<Vec<u8>>,
    pub server: Option<Vec<u8>>,
    pub port: Option<Vec<u8>>,
    pub user: Option<Vec<u8>>,
    pub password: Option<Vec<u8>>,
    pub code: Option<Vec<u8>>,
    /// How many seconds to wait. Zero is no time at all.
    pub wait: u64,
}
/// The most that the head of its answer can have.
pub const HEAD: usize = 16 << 10;

/// Read the head of an answer. Nothing means that more of it has to come, and the error is for the
/// log.
pub fn verdict(input: &[u8]) -> Result<Option<Verdict>, &'static str> {
    let mut own = Verdict::default();
    let mut at = 0;
    let mut is_first = true;
    loop {
        let Some((line, used)) = line(&input[at..]) else {
            return match input.len() > HEAD {
                true => Err("sent too long header"),
                false => Ok(None),
            };
        };
        at += used;
        if std::mem::take(&mut is_first) {
            if !line.starts_with(b"HTTP/") {
                return Err("sent invalid response");
            }
            continue;
        }
        if line.is_empty() {
            return Ok(Some(own));
        }
        let colon = line.iter().position(|byte| *byte == b':');
        let (name, value) = line.split_at(colon.unwrap_or(0));
        let is_sign = |byte: &u8| byte.is_ascii_graphic();
        if name.is_empty() || !name.iter().all(is_sign) || !is_clean(line) {
            return Err("sent invalid header in response");
        }
        let value = value[1..].trim_ascii();
        let slot = match &name.to_ascii_lowercase()[..] {
            b"auth-status" => &mut own.status,
            b"auth-server" => &mut own.server,
            b"auth-port" => &mut own.port,
            b"auth-user" => &mut own.user,
            b"auth-pass" => &mut own.password,
            b"auth-error-code" => &mut own.code,
            b"auth-wait" => {
                let text = std::str::from_utf8(value).unwrap_or_default();
                own.wait = text.parse().unwrap_or(0);
                continue;
            }
            _ => continue,
        };
        *slot = Some(value.into());
    }
}

/// What a server of mail has to answer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Expect {
    /// The greeting of IMAP.
    Ready,
    /// That it waits for the rest of a command of IMAP.
    More,
    /// The end of the command with this tag, whatever comes before it.
    Done,
    /// A good answer of POP3.
    Good,
    /// One of SMTP.
    Fine,
    /// Any answer of SMTP.
    Any,
}
#[derive(Debug, PartialEq)]
pub enum Judged {
    Part,
    /// It is what it has to be, and has so many bytes.
    Right(usize),
    /// It is not, and up to there is why.
    Wrong(usize),
}
/// Judge the first answer of a server of mail.
pub fn judge(expect: Expect, tag: &[u8], input: &[u8]) -> Judged {
    let mut at = 0;
    loop {
        let Some((line, used)) = line(&input[at..]) else {
            return Judged::Part;
        };
        at += used;
        let is_right = match expect {
            Expect::Ready => line.starts_with(b"* OK"),
            Expect::More => line.starts_with(b"+"),
            Expect::Done => {
                if line.starts_with(b"* ") {
                    continue;
                }
                let rest = line.strip_prefix(tag);
                rest.is_some_and(|rest| rest == b" OK" || rest.starts_with(b" OK "))
            }
            Expect::Good => line.starts_with(b"+OK"),
            Expect::Fine | Expect::Any => {
                let is_code = line.len() >= 3 && line[..3].iter().all(u8::is_ascii_digit);
                if is_code && line.get(3) == Some(&b'-') {
                    continue;
                }
                is_code && (expect == Expect::Any || line[0] == b'2')
            }
        };
        return match is_right {
            true => Judged::Right(at),
            false => Judged::Wrong(at),
        };
    }
}

/// A text for a field of HTTP.
pub fn escaped(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for &byte in text {
        match byte {
            0..=b' ' | b'%' | 127 => out.extend(format!("%{byte:02X}").as_bytes()),
            byte => out.push(byte),
        }
    }
    out
}
/// A value of XCLIENT, whose special characters have to be in hexadecimal: RFC 1891 section 5.
pub fn xtext(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for &byte in text {
        match byte {
            b'+' | b'=' => out.extend(format!("+{byte:02X}").as_bytes()),
            byte if byte.is_ascii_graphic() => out.push(byte),
            byte => out.extend(format!("+{byte:02X}").as_bytes()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(kind: Mailing, input: &[u8]) -> (String, Vec<String>, usize) {
        match read(kind, input, 64) {
            Read::Whole(own, used) => {
                let shown = |own: &Vec<u8>| String::from_utf8_lossy(own).into_owned();
                let name = format!("{} {}", shown(&own.tag), shown(&own.name));
                (name, own.words.iter().map(shown).collect(), used)
            }
            Read::Part(texts) => ("part".into(), Vec::new(), texts),
        }
    }
    /// Words come with quotes, and as texts whose size is known before.
    #[test]
    fn commands() {
        let is = |input: &[u8], name: &str, words: &[&str], used: usize| {
            let words = words.iter().map(|word| word.to_string()).collect();
            let text = String::from_utf8_lossy(input);
            assert_eq!(
                of(Mailing::Imap, input),
                (name.into(), words, used),
                "{text}"
            );
        };
        is(
            b"a login \"us er\" \"pa\\\"ss\"\r\nb",
            "a LOGIN",
            &["us er", "pa\"ss"],
            26,
        );
        is(b"a LOGIN {4}\r\n", "part", &[], 1);
        is(b"a LOGIN {4}\r\nuser {2}\r\n", "part", &[], 2);
        is(
            b"a LOGIN {4}\r\nuser {2}\r\np \r\nx",
            "a LOGIN",
            &["user", "p "],
            27,
        );
        is(b"a LOGIN {4+}\r\nuser {4+}\r\np", "part", &[], 0);
        is(b"a LOGIN {65}\r\nx", "a ", &[], 14);
        is(b"a LOGIN {-1}\r\nx", "a ", &[], 14);
        is(b"a \"x\r\n", "a ", &[], 6);
        is(b"NOOP\r\n", "* ", &[], 6);
        is(b"a+b NOOP\n", "* ", &[], 9);
        let is = |input: &[u8], name: &str, words: &[&str]| {
            let words = words.iter().map(|word| word.to_string()).collect();
            assert_eq!(of(Mailing::Smtp, input), (name.into(), words, input.len()));
        };
        is(
            b"mail  from:<a@b>  size=5\r\n",
            " MAIL",
            &["from:<a@b>", "size=5"],
        );
        is(b"EHLO a\rRCPT b\r\n", " ", &[]);
        is(b"NOOP\n", " NOOP", &[]);
        let Read::Whole(own, _) = read(Mailing::Pop3, b"PASS  p a \r\n", 64) else {
            panic!("a command");
        };
        assert_eq!(own.rest, b"p a ");
    }
    #[test]
    fn answers() {
        let is = |expect, input: &[u8], judged| assert_eq!(judge(expect, b"t", input), judged);
        is(
            Expect::Done,
            b"* CAPABILITY X\r\nt OK in\r\n",
            Judged::Right(25),
        );
        is(
            Expect::Done,
            b"* CAPABILITY X\r\nt OKAY\r\n",
            Judged::Wrong(24),
        );
        is(Expect::Done, b"tt OK in\r\n", Judged::Wrong(10));
        is(Expect::Fine, b"250-a\r\n250-b\r\n", Judged::Part);
        is(Expect::Fine, b"250-a\r\n250 b\r\nx", Judged::Right(14));
        is(Expect::Fine, b"550-a\r\n550 b\r\n", Judged::Wrong(14));
        is(Expect::Any, b"550 b\r\n", Judged::Right(7));
        is(Expect::Any, b"nonsense\r\n", Judged::Wrong(10));
        let own = verdict(b"HTTP/1.1 200 OK\nauth-status: OK\nAuth-Wait:  3 \n\nx");
        let own = own.unwrap().unwrap();
        assert_eq!((own.status, own.wait), (Some(b"OK".into()), 3));
        assert_eq!(verdict(b"HTTP/1.1 200 OK\r\nA: b\r\n"), Ok(None));
        assert!(verdict(b"HTTP/1.1 200 OK\r\nAuth Status: OK\r\n\r\n").is_err());
        assert!(verdict(b"garbage\r\n\r\n").is_err());
        assert_eq!(xtext(b"us er+=\n"), b"us+20er+2B+3D+0A");
    }
    #[test]
    fn damaged_talk() {
        let good: [&[u8]; 5] = [
            b"a LOGIN {4}\r\nuser {2+}\r\np \r\nb NOOP\r\n",
            b"a login \"us er\" \"pa\\\"ss\"\r\n",
            b"MAIL FROM:<a@b> SIZE=5\r\n",
            b"HTTP/1.0 200 OK\r\nAuth-Status: OK\r\nAuth-Server: 127.0.0.1\r\nAuth-Wait: 3\r\n\r\n",
            b"250-a\r\n250 b\r\n",
        ];
        let good = good.map(<[u8]>::to_vec);
        bu_damage::run("the talk of mail", 4000, 1 << 20, &good, |bytes| {
            for kind in [Mailing::Imap, Mailing::Pop3, Mailing::Smtp] {
                let mut rest = bytes;
                while let Read::Whole(_, used) = read(kind, rest, 64) {
                    assert!(used > 0);
                    rest = &rest[used..];
                }
            }
            let _ = verdict(bytes);
            for expect in [Expect::Ready, Expect::More, Expect::Done, Expect::Fine] {
                let _ = judge(expect, b"a", bytes);
            }
        });
    }
}
