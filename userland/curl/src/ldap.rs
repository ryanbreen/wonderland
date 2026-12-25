//! ldap:// and ldaps:// (RFC 4511). A URL names a search (RFC 4516), and the
//! entries that it finds are the output, in the form of the original. Logins
//! are simple ones, or use SASL (RFC 4513).
use super::{
    address::Parts,
    meter,
    sasl::{self, Login, Turn},
    talk::{self, failed, Talk, Upgrade},
    trace,
    transfer::{Counted, Try, TIME},
    Error, Result,
};
use bu_http::{
    auth::{base64, unbase64},
    url::{decode, Url},
    Paced,
};
use std::{cell::Cell, io, io::Write, time::Instant};

/// Types of values: the universal ones, and those of the messages.
const FLAG: u8 = 0x01;
const NUMBER: u8 = 0x02;
const BYTES: u8 = 0x04;
const CHOICE: u8 = 0x0a;
const LIST: u8 = 0x30;
const BIND: u8 = 0x60;
const BOUND: u8 = 0x61;
const SEARCH: u8 = 0x63;
const ENTRY: u8 = 0x64;
const DONE: u8 = 0x65;
const REFERENCE: u8 = 0x73;
const EXTENDED: u8 = 0x77;
const EXTENDED_REPLY: u8 = 0x78;
const INTERIM: u8 = 0x79;
/// The end of a session: UnbindRequest, which has no value.
const UNBIND: [u8; 2] = [0x42, 0];
/// The name of StartTLS (section 4.14.1).
const START_TLS: &[u8] = b"1.3.6.1.4.1.1466.20037";
/// The size of the largest message that counts.
const LARGEST: usize = 256 << 20;
/// How much of the output waits before it goes out.
const PIECE: usize = 64 << 10;

/// Results (appendix A) that mean something here.
const MORE_LOGIN: u32 = 14;
const SIZE_LIMIT: u32 = 4;

const BROKEN: Error = (56, "Failure when receiving data from the peer");
const LOST: Error = (
    56,
    "LDAP local: search ldap_result Can't contact LDAP server",
);
const UNREACHED: Error = (
    7,
    "LDAP local: connecting ldap_result Can't contact LDAP server",
);
const FILTER: Error = (39, "LDAP local: ldap_search_ext Bad search filter");

/// A value with its type and its length (section 5.1).
fn value(kind: u8, parts: &[&[u8]]) -> Vec<u8> {
    let size: usize = parts.iter().map(|part| part.len()).sum();
    let mut out = vec![kind];
    if size < 0x80 {
        out.push(size as u8);
    } else {
        let bytes = (size as u64).to_be_bytes();
        let zeros = bytes.iter().take_while(|b| **b == 0).count();
        out.push(0x80 | (bytes.len() - zeros) as u8);
        out.extend(&bytes[zeros..]);
    }
    out.extend(parts.concat());
    out
}
fn number(number: u32) -> Vec<u8> {
    let bytes = [&[0][..], &number.to_be_bytes()].concat();
    // The first bit is the sign.
    let zeros = bytes.windows(2).take_while(|w| w[0] == 0 && w[1] < 0x80);
    value(NUMBER, &[&bytes[zeros.count()..]])
}
/// The type of the first value, where its content starts, and where it ends.
/// The result is None while the bytes do not tell.
fn frame(bytes: &[u8]) -> Result<Option<(u8, usize, usize)>> {
    let [kind, first, rest @ ..] = bytes else {
        return Ok(None);
    };
    let count = usize::from(first & 0x7f);
    let (start, size) = match first {
        0..=0x7f => (2, count),
        // No length can be open here (section 5.1).
        0x81..=0x88 => {
            let Some(size) = rest.get(..count) else {
                return Ok(None);
            };
            let size = size.iter().fold(0, |all: u64, b| all << 8 | u64::from(*b));
            let size = usize::try_from(size).unwrap_or(usize::MAX);
            (2 + count, size)
        }
        _ => return Err(BROKEN),
    };
    if size > LARGEST {
        return Err((56, "An LDAP message has to be smaller than 256 MiB"));
    }
    Ok(Some((*kind, start, start + size)))
}
/// The values in a value that came as a whole.
struct Values<'a>(&'a [u8]);
impl<'a> Values<'a> {
    fn next(&mut self) -> Result<Option<(u8, &'a [u8])>> {
        if self.0.is_empty() {
            return Ok(None);
        }
        let (kind, start, end) = frame(self.0)?.ok_or(BROKEN)?;
        let own = self.0.get(start..end).ok_or(BROKEN)?;
        self.0 = &self.0[end..];
        Ok(Some((kind, own)))
    }
    fn take(&mut self, kind: u8) -> Result<&'a [u8]> {
        match self.next()? {
            Some((own, bytes)) if own == kind => Ok(bytes),
            _ => Err(BROKEN),
        }
    }
    fn number(&mut self, kind: u8) -> Result<u32> {
        let bytes = self.take(kind)?;
        if bytes.is_empty() || bytes.len() > 5 || bytes[0] >= 0x80 {
            return Err(BROKEN);
        }
        let number = bytes.iter().fold(0, |all: u64, b| all << 8 | u64::from(*b));
        u32::try_from(number).map_err(|_| BROKEN)
    }
}

/// What the end of an operation says (section 4.1.9).
struct End {
    code: u32,
    text: Vec<u8>,
    /// What the server says to a step of a login.
    proof: Option<Vec<u8>>,
}
impl End {
    /// For %{response_code}.
    fn status(&self) -> u16 {
        u16::try_from(self.code).unwrap_or(u16::MAX)
    }
    fn read(bytes: &[u8]) -> Result<Self> {
        let mut values = Values(bytes);
        let code = values.number(CHOICE)?;
        values.take(BYTES)?;
        let text = values.take(BYTES)?.to_vec();
        let mut proof = None;
        while let Some((kind, bytes)) = values.next()? {
            if kind == 0x87 {
                proof = Some(bytes.to_vec());
            }
        }
        Ok(Self { code, text, proof })
    }
}

/// The search that a URL names.
#[derive(Debug, PartialEq)]
struct Search {
    base: Vec<u8>,
    scope: u8,
    names: Vec<Vec<u8>>,
    filter: Option<Vec<u8>>,
}
const WRONG: Error = (3, "LDAP local: bad URL");
impl Search {
    /// Take apart what follows the host in a URL.
    fn read(text: &[u8]) -> Result<Self> {
        let text = text.strip_prefix(b"/").unwrap_or(text);
        let mut parts = text.split(|b| *b == b'?').map(plain);
        let mut part = || parts.next().map(|part| part.ok_or(WRONG)).transpose();
        let base = part()?.unwrap_or_default();
        let names = part()?.unwrap_or_default();
        let names = names.split(|b| *b == b',').filter(|name| !name.is_empty());
        let names = names.map(<[u8]>::to_vec).collect();
        let scope = match &part()?.unwrap_or_default().to_ascii_lowercase()[..] {
            b"" | b"base" => 0,
            b"one" | b"onelevel" => 1,
            b"sub" | b"subtree" => 2,
            b"children" | b"subordinate" => 3,
            _ => return Err((3, "LDAP local: bad or missing scope")),
        };
        let filter = part()?.filter(|text| !text.is_empty());
        let extensions = part()?;
        if part()?.is_some() {
            return Err(WRONG);
        }
        if extensions.is_some_and(|all| all.iter().all(|b| *b == b',')) {
            return Err((3, "LDAP local: bad or missing extensions"));
        }
        Ok(Self {
            base,
            scope,
            names,
            filter,
        })
    }
    /// The request (section 4.5.1). An alias is an entry like any other, and
    /// there are no limits.
    fn request(&self) -> Option<Vec<u8>> {
        let filter = match &self.filter {
            None => value(0x87, &[b"objectclass"]),
            Some(text) => filter(text)?,
        };
        let names = self.names.iter().map(|name| value(BYTES, &[name]));
        let names = names.collect::<Vec<_>>().concat();
        let parts = [
            value(BYTES, &[&self.base]),
            value(CHOICE, &[&[self.scope]]),
            value(CHOICE, &[&[0]]),
            number(0),
            number(0),
            value(FLAG, &[&[0]]),
            filter,
            value(LIST, &[&names]),
        ];
        Some(value(SEARCH, &[&parts.concat()]))
    }
}
/// Text without its escapes, or None if one of them is wrong or means a NUL.
fn plain(text: &[u8]) -> Option<Vec<u8>> {
    let whole = |rest: &[u8]| {
        let digits = rest.get(1..3);
        digits.is_some_and(|two| two.iter().all(u8::is_ascii_hexdigit))
    };
    let mut marks = (0..text.len()).filter(|at| text[*at] == b'%');
    let out = marks.all(|at| whole(&text[at..])).then(|| decode(text))?;
    (!out.contains(&0)).then_some(out)
}

/// The filter of a search (RFC 4515), or None if it is none. Blanks can stand
/// around the filters in a set, and one filter alone needs no parentheses.
fn filter(text: &[u8]) -> Option<Vec<u8>> {
    if !text.starts_with(b"(") {
        return item(text);
    }
    // The sets that are open: the type, how many filters, and those.
    let mut open: Vec<(u8, usize, Vec<u8>)> = Vec::new();
    let mut rest = text;
    loop {
        let done = match rest {
            [b'(', tail @ ..] => {
                let tail = tail.trim_ascii_start();
                let set = match tail.first()? {
                    b'&' => Some(0xa0),
                    b'|' => Some(0xa1),
                    b'!' => Some(0xa2),
                    _ => None,
                };
                if let Some(set) = set {
                    open.push((set, 0, Vec::new()));
                    rest = tail[1..].trim_ascii_start();
                    continue;
                }
                let end = bare(tail, b')')?;
                rest = &tail[end + 1..];
                item(&tail[..end])?
            }
            [b')', tail @ ..] => {
                let (set, count, filters) = open.pop()?;
                if set == 0xa2 && count != 1 {
                    return None;
                }
                rest = tail;
                value(set, &[&filters])
            }
            _ => return None,
        };
        let Some((_, count, filters)) = open.last_mut() else {
            return rest.is_empty().then_some(done);
        };
        *count += 1;
        filters.extend(done);
        rest = rest.trim_ascii_start();
    }
}
/// Where this byte is first, without a "\" in front.
fn bare(text: &[u8], which: u8) -> Option<usize> {
    let mut at = 0;
    loop {
        match *text.get(at)? {
            b'\\' => at += 2,
            byte if byte == which => return Some(at),
            _ => at += 1,
        }
    }
}
/// One comparison, which is a filter that holds no others.
fn item(text: &[u8]) -> Option<Vec<u8>> {
    if bare(text, b'(').or(bare(text, b')')).is_some() {
        return None;
    }
    let (left, right) = text.split_at(text.iter().position(|b| *b == b'=')?);
    let right = &right[1..];
    let (kind, name) = match left {
        [name @ .., b'>'] => (0xa5, name),
        [name @ .., b'<'] => (0xa6, name),
        [name @ .., b'~'] => (0xa8, name),
        [name @ .., b':'] => return extensible(name, right),
        name => (0xa3, name),
    };
    let named = value(BYTES, &[Some(name).filter(|name| attribute(name))?]);
    let mut pieces = Vec::new();
    let mut last = right;
    while let Some(at) = bare(last, b'*') {
        pieces.push(literal(&last[..at])?);
        last = &last[at + 1..];
    }
    let last = literal(last)?;
    let [first, middle @ ..] = &pieces[..] else {
        return Some(value(kind, &[&named, &value(BYTES, &[&last])]));
    };
    if kind != 0xa3 || middle.iter().any(Vec::is_empty) {
        return None;
    }
    if right == b"*" {
        return Some(value(0x87, &[name]));
    }
    let mut all = Vec::new();
    let ends = [(0x80, first)].into_iter();
    let middle = middle.iter().map(|piece| (0x81, piece));
    for (kind, piece) in ends.chain(middle).chain([(0x82, &last)]) {
        if !piece.is_empty() {
            all.extend(value(kind, &[piece]));
        }
    }
    Some(value(0xa4, &[&named, &value(LIST, &[&all])]))
}
/// A comparison by a rule that has a name: an attribute, ":dn", and ":" with
/// the rule. The attribute or the rule can be missing.
fn extensible(left: &[u8], right: &[u8]) -> Option<Vec<u8>> {
    let mut parts = left.split(|b| *b == b':').peekable();
    let name = parts.next().unwrap_or_default();
    let dn = parts.next_if(|word| word.eq_ignore_ascii_case(b"dn"));
    let rule = parts.next().unwrap_or_default();
    let fits = |word: &[u8]| word.is_empty() || attribute(word);
    if name.is_empty() && rule.is_empty() {
        return None;
    }
    if parts.next().is_some() || !fits(name) || !fits(rule) || bare(right, b'*').is_some() {
        return None;
    }
    let mut all = Vec::new();
    for (kind, word) in [(0x81, rule), (0x82, name)] {
        if !word.is_empty() {
            all.extend(value(kind, &[word]));
        }
    }
    all.extend(value(0x83, &[&literal(right)?]));
    if dn.is_some() {
        all.extend(value(0x84, &[&[0xff]]));
    }
    Some(value(0xa9, &[&all]))
}
/// Whether this can name an attribute: a word or numbers with dots, and options
/// after ";" (RFC 4512 section 2.5).
fn attribute(name: &[u8]) -> bool {
    let word = |part: &[u8]| {
        let fits = |b: &u8| b.is_ascii_alphanumeric() || *b == b'-';
        !part.is_empty() && part.iter().all(fits)
    };
    let mut parts = name.split(|b| *b == b';');
    let first = parts.next().unwrap_or_default();
    let numbers = |first: &[u8]| {
        let mut numbers = first.split(|b| *b == b'.');
        numbers.all(|part| !part.is_empty() && part.iter().all(u8::is_ascii_digit))
    };
    let letter = first.first().is_some_and(u8::is_ascii_alphabetic);
    (letter && word(first) || numbers(first)) && parts.all(word)
}
/// A value without its escapes: "\" and two digits, or "\" and a byte that has
/// a meaning here.
fn literal(mut text: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    while let [first, tail @ ..] = text {
        (text, _) = match (first, tail) {
            (b'\\', [byte @ (b'*' | b'(' | b')' | b'\\'), tail @ ..]) => (tail, out.push(*byte)),
            (b'\\', [high, low, tail @ ..]) => {
                let digit = |b: &u8| char::from(*b).to_digit(16);
                (tail, out.push((digit(high)? << 4 | digit(low)?) as u8))
            }
            (b'\\', _) => return None,
            _ => (tail, out.push(*first)),
        };
    }
    Some(out)
}

/// Hand out what the output has of an entry (section 4.5.2), in pieces: a few bytes from the
/// server can stand for a line with a long name, so all of them together can be far larger than
/// the entry. The trace of the reference gets each piece on its own too.
fn show(entry: &[u8], out: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
    let mut add = |piece: &[u8]| {
        if piece.is_empty() {
            return Ok(());
        }
        trace::got(piece);
        out(piece)
    };
    let mut parts = Values(entry);
    let name = parts.take(BYTES)?;
    // Nothing that a server sends can look like another line.
    if name.iter().any(|b| matches!(b, b'\n' | b'\r')) {
        add(b"DN:: ")?;
        add(&base64(name))?;
    } else {
        add(if name.is_empty() { b"DN:" } else { b"DN: " })?;
        add(name)?;
    }
    add(b"\n")?;
    let mut attributes = Values(parts.take(LIST)?);
    while let Some((kind, attribute)) = attributes.next()? {
        let mut parts = Values(attribute);
        let name = parts.take(BYTES)?;
        if kind != LIST || name.iter().any(u8::is_ascii_control) {
            return Err(BROKEN);
        }
        let mut values = Values(parts.take(0x31)?);
        let first = values.next()?;
        let mut next = first.or(Some((BYTES, b"")));
        while let Some((kind, own)) = next {
            if kind != BYTES {
                return Err(BROKEN);
            }
            add(b"\t")?;
            add(name)?;
            add(b":")?;
            if coded(name, own) {
                add(b": ")?;
                add(&base64(own))?;
            } else if !own.is_empty() {
                add(b" ")?;
                add(own)?;
            }
            add(b"\n")?;
            next = values.next()?;
        }
        if first.is_some() {
            add(b"\n")?;
        }
    }
    add(b"\n")
}
/// Whether a value is in Base64 in the output.
fn coded(name: &[u8], value: &[u8]) -> bool {
    let binary = name.len() > 7 && name.ends_with(b";binary");
    let blank = |b: Option<&u8>| matches!(b, Some(b' ' | b'\t'));
    let plain = |b: &u8| matches!(b, b' '..=b'~' | b'\t' | 0x0b | 0x0c);
    let ends = blank(value.first()) || blank(value.last());
    !value.is_empty() && (binary || ends || !value.iter().all(plain))
}

pub(crate) fn ldap(this: &mut Try, url: &Url, name: &'static str) -> Result<()> {
    // A "#" has no meaning in these URLs (RFC 4516 section 2).
    let mut text = url.target.clone();
    if let Some(more) = Parts::read(None, &this.info.effective).fragment {
        text.push(b'#');
        text.extend(more);
    }
    let search = match url.login {
        Some(_) => Err(WRONG),
        None => Search::read(&text),
    };
    let search = search.inspect_err(|_| this.info.scheme = None)?;
    let login = Login::read(this, url, None, "ldap", &[])
        .map_err(|_| (49, "Malformed option provided in a setopt"))?;
    loop {
        let mut talk = Talk::open(this, url, name, name == "ldaps")?;
        let mut session = Session {
            talk: &mut talk,
            gone: UNREACHED,
            heard: false,
        };
        let result = session.run(this, url, &search, &login);
        let heard = session.heard;
        let farewell = std::mem::take(&mut talk.farewell);
        match result {
            Ok(()) => {
                talk.farewell = farewell;
                talk.leave(this);
                return this.sink.finish();
            }
            // The server left before it saw the request.
            Err(LOST) if talk.old && !heard => {
                trace::info("Connection died, retrying a fresh connect (retry count: 1)");
                talk.fail(this, LOST);
            }
            Err(error) => {
                if error.0 != TIME.0 {
                    let _ = talk.give(&farewell);
                }
                return Err(talk.fail(this, error));
            }
        }
    }
}

struct Session<'t> {
    talk: &'t mut Talk,
    /// What it means when the server is gone.
    gone: Error,
    /// Whether the server said anything during this transfer.
    heard: bool,
}
impl Session<'_> {
    fn run(&mut self, this: &mut Try, url: &Url, search: &Search, login: &Login) -> Result<()> {
        if !self.talk.old {
            let upgraded = !self.talk.secure && self.protect(this, url)?;
            self.login(this, login, upgraded)?;
            self.talk.begin(this);
        }
        self.gone = LOST;
        let address = String::from_utf8_lossy(&this.info.effective);
        trace::info(&format!("LDAP local: {address}"));
        let request = search.request().ok_or(FILTER)?;
        if this.opts.has("head") {
            return Ok(());
        }
        let size = Cell::new(0);
        let counted = Counted::new(&mut *this.sink, this.opts, &size);
        let mut out = Paced::new(counted, this.opts.size("limit-rate"), this.deadline)
            .since(this.info.start)
            .whole();
        let mut unwritten = None;
        let mut write = |text: &mut Vec<u8>| {
            meter::got(text.len());
            out.write_all(text).map_err(|error| {
                unwritten = Some(error);
                BROKEN
            })?;
            text.clear();
            Ok(())
        };
        let mut text = Vec::new();
        let end = self.find(&request, |entry| {
            show(entry, &mut |piece| {
                text.extend(piece);
                match text.len() < PIECE {
                    true => Ok(()),
                    false => write(&mut text),
                }
            })?;
            write(&mut text)
        });
        this.info.size = size.get();
        if let Some(error) = unwritten {
            return Err(talk::told(this, error));
        }
        let end = end?;
        this.info.status = end.status();
        if !matches!(end.code, 0 | SIZE_LIMIT) {
            let (what, text) = (meaning(end.code), String::from_utf8_lossy(&end.text));
            return Err(failed(
                39,
                format!("LDAP remote: search failed {what} {text}"),
            ));
        }
        trace::info("abort upload");
        trace::got(b"");
        Ok(())
    }
    /// Turn to TLS, if the user wants that (section 4.14). The result is whether
    /// that happened.
    fn protect(&mut self, this: &mut Try, url: &Url) -> Result<bool> {
        let tls = Upgrade::read(this.opts);
        if tls == Upgrade::No {
            return Ok(false);
        }
        let id = self.ask(&value(EXTENDED, &[&value(0x80, &[START_TLS])]))?;
        let end = self.end(id, EXTENDED_REPLY)?;
        this.info.status = end.status();
        match end.code {
            // The reference has one status for all that goes wrong there.
            0 => self
                .talk
                .upgrade(this, url)
                .map(|()| true)
                .map_err(|error| match error {
                    error if error.0 == TIME.0 => error,
                    (_, text) => (64, text),
                }),
            _ if tls == Upgrade::Try => Ok(false),
            code => Err(refused(code).unwrap_or((64, "Requested SSL level failed"))),
        }
    }
    fn login(&mut self, this: &mut Try, login: &Login, upgraded: bool) -> Result<()> {
        let opts = this.opts;
        let named = opts
            .get("login-options")
            .is_some_and(|text| !text.is_empty());
        let bearer = opts.has("oauth2-bearer") || opts.has("anyauth");
        if named || bearer || sasl::ways(opts).is_some() {
            return self.prove(this, login);
        }
        // As in the reference, a server hears that there is no user only if
        // nothing came before.
        if upgraded && !login.given {
            return Ok(());
        }
        let (user, password) = login.pair();
        let id = self.ask(&bind(user, 0x80, password))?;
        let end = self.end(id, BOUND)?;
        this.info.status = end.status();
        match end.code {
            0 => Ok(()),
            code => Err(refused(code).unwrap_or((38, "LDAP: cannot bind"))),
        }
    }
    /// Log in with SASL. The server names its mechanisms (RFC 4512 section
    /// 5.1).
    fn prove(&mut self, this: &mut Try, login: &Login) -> Result<()> {
        let search = Search {
            base: Vec::new(),
            scope: 0,
            names: vec![b"supportedSASLMechanisms".to_vec()],
            filter: None,
        };
        let mut offered = Vec::new();
        self.find(&search.request().ok_or(FILTER)?, |entry| {
            let mut parts = Values(entry);
            parts.take(BYTES)?;
            let mut attributes = Values(parts.take(LIST)?);
            while let Some((_, attribute)) = attributes.next()? {
                let mut parts = Values(attribute);
                parts.take(BYTES)?;
                let mut values = Values(parts.take(0x31)?);
                while let Some((_, name)) = values.next()? {
                    let new = sasl::known(name).filter(|name| !offered.contains(name));
                    offered.extend(new);
                }
            }
            Ok(())
        })?;
        if !login.wanted() {
            return Err((67, "Login denied"));
        }
        let mut channel = Exchange {
            this,
            session: self,
            mechanism: Vec::new(),
        };
        login.prove(&offered, Some(usize::MAX), &mut channel)
    }

    /// Send a request, and give its number. The end of the session has the next
    /// one.
    fn ask(&mut self, request: &[u8]) -> Result<u32> {
        let talk = &mut *self.talk;
        talk.count += 1;
        talk.farewell = value(LIST, &[&number(talk.count + 1), &UNBIND]);
        let bytes = value(LIST, &[&number(talk.count), request]);
        talk.give(&bytes).map_err(|error| self.lost(error))?;
        Ok(self.talk.count)
    }
    fn lost(&self, error: io::Error) -> Error {
        match talk::unheard(error) {
            error if error.0 == TIME.0 => error,
            _ => failed(self.gone.0, self.gone.1.into()),
        }
    }
    /// The next answer to a request (section 4.1.1), and what it is.
    fn answer(&mut self, id: u32) -> Result<(u8, Vec<u8>)> {
        loop {
            let (start, end) = loop {
                let waiting = self.talk.waiting();
                match frame(waiting)? {
                    Some((LIST, start, end)) if end <= waiting.len() => break (start, end),
                    Some((LIST, ..)) | None => {}
                    _ => return Err(BROKEN),
                }
                match self.talk.more() {
                    Ok(Some(_)) => self.heard = true,
                    Ok(None) => return Err(self.lost(io::ErrorKind::UnexpectedEof.into())),
                    Err(error) => return Err(self.lost(error)),
                }
            };
            let mut message = Values(&self.talk.waiting()[start..end]);
            let number = message.number(NUMBER)?;
            let (kind, own) = message.next()?.ok_or(BROKEN)?;
            let found = (number == id).then(|| (kind, own.to_vec()));
            self.talk.consume(end);
            match found {
                Some(found) => return Ok(found),
                // The server says why it leaves (section 4.4.1).
                None if number == 0 => {
                    return Err(self.lost(io::ErrorKind::UnexpectedEof.into()));
                }
                None => {}
            }
        }
    }
    /// The answer to a request that has only one.
    fn end(&mut self, id: u32, kind: u8) -> Result<End> {
        match self.answer(id)? {
            (own, bytes) if own == kind => End::read(&bytes),
            _ => Err(BROKEN),
        }
    }
    /// Send a search, and hand out the entries that it finds. Where else some
    /// could be, and what is only a word on the way, is no part of the output.
    fn find(&mut self, request: &[u8], mut each: impl FnMut(&[u8]) -> Result<()>) -> Result<End> {
        let id = self.ask(request)?;
        loop {
            match self.answer(id)? {
                (ENTRY, bytes) => each(&bytes)?,
                (DONE, bytes) => return End::read(&bytes),
                (REFERENCE | INTERIM, _) => {}
                _ => return Err(BROKEN),
            }
        }
    }
}
/// The request of a login (section 4.2).
fn bind(user: &[u8], kind: u8, proof: &[u8]) -> Vec<u8> {
    let parts = [number(3), value(BYTES, &[user]), value(kind, &[proof])];
    value(BIND, &[&parts.concat()])
}
/// The error for a result that has one of its own.
fn refused(code: u32) -> Option<Error> {
    Some(match code {
        2 => (1, "Unsupported protocol"),
        49 => (67, "Login denied"),
        50 => (9, "Access denied to remote resource"),
        _ => return None,
    })
}

struct Exchange<'a, 'b, 'o, 't> {
    this: &'a mut Try<'b, 'o>,
    session: &'a mut Session<'t>,
    mechanism: Vec<u8>,
}
impl sasl::Channel for Exchange<'_, '_, '_, '_> {
    fn begin(&mut self, mechanism: &str, first: Option<&[u8]>) -> Result<Turn> {
        self.mechanism = value(BYTES, &[mechanism.as_bytes()]);
        self.step(first)
    }
    fn answer(&mut self, text: &[u8]) -> Result<Turn> {
        self.step(Some(text))
    }
    fn limit(&self) -> Option<Instant> {
        self.session.talk.limit()
    }
}
impl Exchange<'_, '_, '_, '_> {
    fn step(&mut self, text: Option<&[u8]>) -> Result<Turn> {
        // Here, a text is there or not, and "=" is an empty one.
        let text = match text {
            Some(b"*") => return Ok(Turn::Denied),
            Some(b"=") => Some(Vec::new()),
            Some(text) => Some(unbase64(text).ok_or(BROKEN)?),
            None => None,
        };
        let text = text.map_or(Vec::new(), |text| value(BYTES, &[&text]));
        let proof = [&self.mechanism[..], &text].concat();
        let id = self.session.ask(&bind(b"", 0xa3, &proof))?;
        let end = self.session.end(id, BOUND)?;
        self.this.info.status = end.status();
        Ok(match end.code {
            0 => Turn::Done,
            MORE_LOGIN => Turn::More(base64(&end.proof.unwrap_or_default())),
            _ => Turn::Denied,
        })
    }
}

/// The words of the reference for a result.
fn meaning(code: u32) -> &'static str {
    match code {
        1 => "Operations error",
        2 => "Protocol error",
        3 => "Time limit exceeded",
        5 => "Compare False",
        6 => "Compare True",
        7 => "Authentication method not supported",
        8 => "Strong(er) authentication required",
        9 => "Partial results and referral received",
        10 => "Referral",
        11 => "Administrative limit exceeded",
        12 => "Critical extension is unavailable",
        13 => "Confidentiality required",
        14 => "SASL bind in progress",
        16 => "No such attribute",
        17 => "Undefined attribute type",
        18 => "Inappropriate matching",
        19 => "Constraint violation",
        20 => "Type or value exists",
        21 => "Invalid syntax",
        32 => "No such object",
        33 => "Alias problem",
        34 => "Invalid DN syntax",
        35 => "Entry is a leaf",
        36 => "Alias dereferencing problem",
        47 => "Proxy Authorization Failure (X)",
        48 => "Inappropriate authentication",
        49 => "Invalid credentials",
        50 => "Insufficient access",
        51 => "Server is busy",
        52 => "Server is unavailable",
        53 => "Server is unwilling to perform",
        54 => "Loop detected",
        64 => "Naming violation",
        65 => "Object class violation",
        66 => "Operation not allowed on non-leaf",
        67 => "Operation not allowed on RDN",
        68 => "Already exists",
        69 => "Cannot modify object class",
        70 => "Results too large",
        71 => "Operation affects multiple DSAs",
        76 => "Virtual List View error",
        80 => "Other (e.g., implementation specific) error",
        113 => "LCUP Resources Exhausted",
        114 => "LCUP Security Violation",
        115 => "LCUP Invalid Data",
        116 => "LCUP Unsupported Scheme",
        117 => "LCUP Reload Required",
        118 => "Cancelled",
        119 => "No Operation to Cancel",
        120 => "Too Late to Cancel",
        121 => "Cannot Cancel",
        122 => "Assertion Failed",
        123 => "Proxied Authorization Denied",
        _ => "Unknown error",
    }
}

#[test]
fn values() {
    // The lengths around each change of their form (section 5.1).
    for (size, want) in [
        (0, &[4, 0][..]),
        (127, &[4, 127]),
        (128, &[4, 0x81, 128]),
        (256, &[4, 0x82, 1, 0]),
        (65_536, &[4, 0x83, 1, 0, 0]),
    ] {
        let out = value(BYTES, &[&vec![0; size]]);
        assert_eq!(&out[..want.len()], want);
        assert_eq!(frame(&out), Ok(Some((BYTES, want.len(), out.len()))));
        assert_eq!(frame(&out[..want.len() - 1]), Ok(None));
    }
    for (count, want) in [
        (0, &[2, 1, 0][..]),
        (127, &[2, 1, 127]),
        (128, &[2, 2, 0, 128]),
        (65_536, &[2, 3, 1, 0, 0]),
    ] {
        assert_eq!(number(count), want);
        assert_eq!(Values(want).number(NUMBER), Ok(count));
    }
    // A length that is open, too large, or longer than the value around it.
    assert_eq!(frame(&[LIST, 0x80, 0, 0]), Err(BROKEN));
    assert!(frame(&[LIST, 0x88, 255, 255, 255, 255, 255, 255, 255, 255]).is_err());
    assert_eq!(Values(&[4, 3, 0]).take(BYTES), Err(BROKEN));
}
#[test]
fn filters() {
    // What the reference sends for each.
    for (text, want) in [
        ("a=b ", &b"\xa3\x07\x04\x01a\x04\x02b "[..]),
        ("(&)", b"\xa0\0"),
        ("( a=)", b"\xa3\x05\x04\x01a\x04\0"),
        ("(! (a=*) )", b"\xa2\x03\x87\x01a"),
        ("(a=*b*)", b"\xa4\x08\x04\x01a\x30\x03\x81\x01b"),
        ("(a=\\*\\2A)", b"\xa3\x07\x04\x01a\x04\x02**"),
        ("(a::=b)", b"\xa9\x06\x82\x01a\x83\x01b"),
        ("(a:DN:=b)", b"\xa9\x09\x82\x01a\x83\x01b\x84\x01\xff"),
    ] {
        assert_eq!(filter(text.as_bytes()).as_deref(), Some(want), "{text}");
    }
    let bad = [
        "",
        "a",
        "()",
        "(a)",
        "=b",
        "(!)",
        "(&a=b)",
        "((a=b))",
        " (a=b)",
        "(a=b) ",
        "a=b)",
        "(a =b)",
        "(a=\\",
        "(a=\\2)",
        "(a=b**c)",
        "(a~=*)",
        "(1.2.=b)",
        "(1a=b)",
        "(a;=b)",
        "(a:x:dn:=b)",
        "(:dn:=b)",
        "(a:=b*)",
        "&(a=b)",
    ];
    for text in bad {
        assert_eq!(filter(text.as_bytes()), None, "{text}");
    }
    // Sets in sets need no stack.
    let deep = "(!".repeat(5_000) + "(a=b)" + &")".repeat(5_000);
    assert!(filter(deep.as_bytes()).is_some());
}
#[test]
fn an_entry_comes_in_pieces() {
    // 250 values of two bytes, each of which is a line with the long name.
    let name = "n".repeat(100_000);
    let values = value(0x31, &[&b"\x04\0".repeat(250)]);
    let own = value(LIST, &[&value(BYTES, &[name.as_bytes()]), &values]);
    let entry = [value(BYTES, &[b"a"]), value(LIST, &[&own])].concat();
    let (mut all, mut most) = (0, 0);
    let mut count = |piece: &[u8]| {
        all += piece.len();
        most = most.max(piece.len());
        Ok(())
    };
    show(&entry, &mut count).unwrap();
    assert_eq!((all, most), (6 + 250 * 100_003 + 2, 100_000));
    // It ends where the output does.
    let mut calls = 0;
    let mut full = |_: &[u8]| {
        calls += 1;
        Err(BROKEN)
    };
    assert_eq!(show(&entry, &mut full), Err(BROKEN));
    assert_eq!(calls, 1);
}
