//! What differs from the goldens because a program of ours has a name of its own. The goldens
//! are the original's, as it wrote them, and all other bytes have to be the same.
use std::sync::LazyLock;

struct Renamed {
    ours: &'static str,
    original: &'static str,
    /// What the original calls itself inside a message. A message that begins with the name of
    /// the program has `{prog}` there, or begins with the name that ours was called by.
    inside: Option<&'static str>,
}
static RENAMED: LazyLock<Vec<Renamed>> = LazyLock::new(|| {
    let rows = include_str!("../../../renamed.tsv").lines().filter(|row| !row.starts_with('#'));
    let rows = rows.map(|row| {
        let mut fields = row.split('\t');
        let mut field = || fields.next().expect("a row of renamed.tsv has three fields");
        let (ours, original, inside) = (field(), field(), field());
        Renamed { ours, original, inside: Some(inside).filter(|name| *name != "-") }
    });
    rows.collect()
});

/// The original's name of a program of ours, which is the same for most.
pub fn original(name: &str) -> &str {
    let found = RENAMED.iter().find(|row| row.ours == name);
    found.map_or(name, |row| row.original)
}
/// Our name of an original.
pub fn ours(name: &str) -> &str {
    let found = RENAMED.iter().find(|row| row.original == name);
    found.map_or(name, |row| row.ours)
}

/// A golden of the original, with our name inside its messages.
pub fn expected(program: &str, golden: Vec<u8>) -> Vec<u8> {
    let row = RENAMED.iter().find(|row| row.ours == program);
    match row.and_then(|row| Some((row.inside?, row.ours))) {
        Some((theirs, ours)) => replace(&golden, theirs.as_bytes(), ours.as_bytes()),
        None => golden,
    }
}

/// The pages that nginx makes itself, by their code and length. teapot's name is at the foot
/// of its own, which are one letter longer. The second page of 400 is for a request that came
/// without TLS to a port that has it.
const PAGES: [(u16, usize); 14] = [
    (301, 162),
    (302, 138),
    (308, 164),
    (400, 150),
    (400, 248),
    (401, 172),
    (403, 146),
    (404, 146),
    (405, 150),
    (412, 166),
    (413, 176),
    (416, 190),
    (429, 162),
    (502, 150),
];
/// What teapot sent, and the lines about it in a log, as nginx sends and logs them: with its
/// name as the server, and with the lengths that its own pages have.
pub fn as_nginx(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    // The code of the answer whose head these lines are in.
    let mut code = None;
    for line in bytes.split_inclusive(|byte| *byte == b'\n') {
        let text = line.trim_ascii_end();
        let end = &line[text.len()..];
        let mut words = text.split(|byte| *byte == b' ');
        if text.starts_with(b"HTTP/") {
            code = words.nth(1).and_then(number);
        }
        let changed = match text {
            b"" => {
                code = None;
                None
            }
            b"Server: teapot" => Some(b"Server: nginx".to_vec()),
            b"server: teapot" => Some(b"server: nginx".to_vec()),
            b"<hr><center>teapot</center>" => Some(b"<hr><center>nginx</center>".to_vec()),
            _ => code.and_then(|code| length(text, code)).or_else(|| logged(text)),
        };
        out.extend_from_slice(changed.as_deref().unwrap_or(text));
        out.extend_from_slice(end);
    }
    out
}
fn number<T: std::str::FromStr>(text: &[u8]) -> Option<T> {
    std::str::from_utf8(text).ok()?.parse().ok()
}
/// The length that nginx's own page has where teapot's has this one.
fn shorter(code: u16, length: usize) -> Option<String> {
    let is_ours = |page: &&(u16, usize)| **page == (code, length.wrapping_sub(1));
    PAGES.iter().find(is_ours).map(|(_, length)| length.to_string())
}
/// Content-Length: 163, in the head of an answer.
fn length(line: &[u8], code: u16) -> Option<Vec<u8>> {
    let at = line.iter().position(|byte| *byte == b' ')? + 1;
    let (name, value) = line.split_at(at);
    if !name.eq_ignore_ascii_case(b"content-length: ") {
        return None;
    }
    Some([name, shorter(code, number(value)?)?.as_bytes()].concat())
}
/// "GET /docs HTTP/1.1" 301 163 "-", in a log.
fn logged(line: &[u8]) -> Option<Vec<u8>> {
    let mut words: Vec<_> = line.split(|byte| *byte == b' ').collect();
    let place = words.windows(3).position(|words| {
        words[0].ends_with(b"\"") && number::<u16>(words[1]).is_some_and(|code| code > 99)
    })? + 1;
    let length = shorter(number(words[place])?, number(words[place + 1])?)?;
    words[place + 1] = length.as_bytes();
    Some(words.join(&b' '))
}

fn replace(text: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.windows(from.len()).position(|part| part == from) {
        out.extend_from_slice(&rest[..at]);
        out.extend_from_slice(to);
        rest = &rest[at + from.len()..];
    }
    out.extend_from_slice(rest);
    out
}

#[test]
fn only_the_name_and_its_length_change() {
    let sent = b"HTTP/1.1 301 Moved Permanently\r\nServer: teapot\r\nContent-Length: 163\r\n\r\n\
        <hr><center>teapot</center>\r\nContent-Length: 163\r\n";
    let nginx = b"HTTP/1.1 301 Moved Permanently\r\nServer: nginx\r\nContent-Length: 162\r\n\r\n\
        <hr><center>nginx</center>\r\nContent-Length: 163\r\n";
    assert_eq!(as_nginx(sent), nginx);
    let log = b"- a \"GET /x HTTP/1.1\" 301 163 \"-\"\n- a \"GET /x HTTP/1.1\" 200 163 \"-\"\n";
    let same = b"- a \"GET /x HTTP/1.1\" 301 162 \"-\"\n- a \"GET /x HTTP/1.1\" 200 163 \"-\"\n";
    assert_eq!(as_nginx(log), same);
    // A page of the original's length is a difference, and stays one.
    let wrong = b"HTTP/2 404\r\nserver: teapot/1\r\ncontent-length: 162\r\n\r\nteapot\n";
    assert_eq!(as_nginx(wrong), wrong);
    assert_eq!((original("teapot"), ours("certbot"), ours("sort")), ("nginx", "waxseal", "sort"));
    let said = expected("waxseal", b"re-run Certbot, or `certbot renew`".to_vec());
    assert_eq!(said, b"re-run waxseal, or `certbot renew`");
}
