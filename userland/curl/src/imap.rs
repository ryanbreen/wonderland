//! imap:// and imaps:// (RFC 9051 and RFC 3501, with URLs from RFC 5092 and
//! first texts of SASL from RFC 4959). A URL names a mailbox to list, a
//! message to fetch, or a search. -T and -F append a mail to the mailbox.
use super::{
    meter,
    options::Options,
    sasl::{self, Login, Turn},
    split,
    talk::{self, clean, failed, Talk, Upgrade, URL, WEIRD},
    trace,
    transfer::Try,
    Error, Result,
};
use bu_http::url::Url;
use std::time::Instant;

/// What the server can do (`Talk::flags`).
const TLS: u32 = 1;
const EARLY: u32 = 2;
const NO_LOGIN: u32 = 4;
/// The server knew the user from the start (RFC 9051 section 7.1.4).
const KNOWN: u32 = 8;

const MISSING: Error = (78, "Remote file not found");

pub(crate) fn imap(this: &mut Try, url: &Url, name: &'static str) -> Result<()> {
    let opts = this.opts;
    let mut url = url.clone();
    let options = sasl::separate(&mut url);
    let login = Login::read(this, &url, options.as_deref(), "imap", &["LOGIN"]);
    let login = login.inspect_err(|_| this.info.ended = true)?;
    let mut talk = Talk::open(this, &url, name, name == "imaps")?;
    if !talk.old {
        if let Err(error) = greet(this, &url, &login, &mut talk) {
            return Err(talk.fail(this, error));
        }
        // The time for connecting covers all of that.
        talk.begin(this);
    }
    let done = match this.body {
        Some(_) if this.put || opts.has("form") || opts.has("form-string") => {
            append(this, &url, &mut talk)
        }
        _ => ask(this, &url, &mut talk),
    };
    talk.farewell = [&next(&talk)[..], b" LOGOUT\r\n"].concat();
    match done {
        Ok(ended) => {
            talk.leave(this);
            ended?;
            this.sink.finish()
        }
        Err(error) => Err(talk.fail(this, error)),
    }
}

/// The mark of the next command. Its letter tells the connections apart.
fn next(talk: &Talk) -> Vec<u8> {
    let letter = char::from(b'A' + (talk.id % 26) as u8);
    format!("{letter}{:03}", talk.count + 1).into_bytes()
}
/// Send a command. The result is its mark.
fn say(talk: &mut Talk, command: &[u8]) -> Result<Vec<u8>> {
    let tag = next(talk);
    talk.count += 1;
    talk.say(&[&tag[..], b" ", command].concat())?;
    Ok(tag)
}

/// How the server ends a command, or what it asks for before that.
enum End {
    Fine,
    Refused(Vec<u8>),
    More(Vec<u8>),
}
/// How the line with the mark of a command ends it.
fn ended(line: &[u8], tag: &[u8]) -> Option<End> {
    let text = line.strip_prefix(tag)?.strip_prefix(b" ")?.trim_ascii();
    let word = split(text, b' ').0;
    Some(match word.eq_ignore_ascii_case(b"OK") {
        true => End::Fine,
        false => End::Refused(text.to_vec()),
    })
}
/// The words of a line that belongs to no command.
fn untagged(line: &[u8]) -> Option<&[u8]> {
    line.strip_prefix(b"* ")
}
/// What a line is about: its word, or the one after a number.
fn about(text: &[u8]) -> &[u8] {
    let (word, rest) = split(text.trim_ascii_end(), b' ');
    match word.iter().all(u8::is_ascii_digit) && !word.is_empty() {
        true => split(rest, b' ').0,
        false => word,
    }
}
/// The size of the literal that a line ends with, as in "{12}" (RFC 9051
/// section 4.3).
fn literal(line: &[u8]) -> Option<u64> {
    let text = line.trim_ascii_end().strip_suffix(b"}")?;
    let digits = &text[text.iter().rposition(|b| *b == b'{')? + 1..];
    let digits = Some(digits).filter(|d| d.iter().all(u8::is_ascii_digit));
    std::str::from_utf8(digits?).ok()?.parse().ok()
}
/// Read the rest of a line after its literals. What those hold comes from
/// others, such as the sender of a mail, so nothing in it ends a command. The
/// reference takes a line of a mail for the reply to its command.
fn through(this: &mut Try, talk: &mut Talk, first: &[u8]) -> Result<()> {
    let mut left = literal(first);
    while let Some(size) = left {
        let line = talk.line(this)?;
        let size = usize::try_from(size).unwrap_or(usize::MAX);
        left = match line.get(size..).filter(|rest| !rest.is_empty()) {
            Some(rest) => literal(rest),
            None => Some((size - line.len()) as u64),
        };
    }
    Ok(())
}
/// The same for the words of a line that belongs to no command.
fn past(this: &mut Try, talk: &mut Talk, text: &[u8]) -> Result<()> {
    // The texts of these are for people.
    let status = [&b"OK"[..], b"NO", b"BAD", b"BYE", b"PREAUTH"];
    let word = about(text);
    match status.iter().any(|own| word.eq_ignore_ascii_case(own)) {
        true => Ok(()),
        false => through(this, talk, text),
    }
}
/// Hear a command to its end. `each` gets the lines that belong to none.
fn reply(
    this: &mut Try,
    talk: &mut Talk,
    tag: &[u8],
    mut each: impl FnMut(&mut Try, &[u8]) -> Result<()>,
) -> Result<End> {
    loop {
        let line = talk.line(this)?;
        if let Some(end) = ended(&line, tag) {
            return Ok(end);
        }
        if let Some(text) = untagged(&line) {
            each(this, &line)?;
            past(this, talk, text)?;
        } else if let Some(text) = line.strip_prefix(b"+") {
            return Ok(End::More(text.trim_ascii().to_vec()));
        }
    }
}
/// The same for a command that needs nothing more from this side.
fn finish(
    this: &mut Try,
    talk: &mut Talk,
    tag: &[u8],
    mut each: impl FnMut(&mut Try, &[u8]) -> Result<()>,
) -> Result<std::result::Result<(), Vec<u8>>> {
    loop {
        match reply(this, talk, tag, &mut each)? {
            End::Fine => return Ok(Ok(())),
            End::Refused(text) => return Ok(Err(text)),
            End::More(_) => {}
        }
    }
}

/// Everything before the first command of the user.
fn greet(this: &mut Try, url: &Url, login: &Login, talk: &mut Talk) -> Result<()> {
    let opts = this.opts;
    let word = loop {
        let line = talk.line(this)?;
        if let Some(text) = untagged(&line) {
            break about(text).to_ascii_uppercase();
        }
    };
    match &word[..] {
        b"OK" => {}
        b"PREAUTH" => {
            talk.flags = KNOWN;
            trace::info("PREAUTH connection, already authenticated");
        }
        _ => {
            return Err(failed(8, "Got unexpected imap-server response".into()));
        }
    }
    let tls = Upgrade::read(opts);
    let mut offered = abilities(this, talk)?;
    if !talk.secure && tls != Upgrade::No {
        let must = tls == Upgrade::Must;
        // STARTTLS comes before the login (RFC 9051 section 6.2.1), so a
        // server that knows the user already cannot take it.
        if talk.flags & TLS != 0 && talk.flags & KNOWN == 0 {
            let tag = say(talk, b"STARTTLS")?;
            match finish(this, talk, &tag, |_, _| Ok(()))? {
                Ok(()) => {
                    talk.upgrade(this, url)?;
                    // Nothing that came before TLS counts.
                    offered = abilities(this, talk)?;
                }
                Err(_) if must => return Err(failed(64, "STARTTLS denied".into())),
                Err(_) => {}
            }
        } else if must {
            return Err(failed(64, "STARTTLS not available.".into()));
        }
    }
    if !login.wanted() || talk.flags & KNOWN != 0 {
        return Ok(());
    }
    if login.able(&offered) || talk.flags & NO_LOGIN != 0 || !login.falls("LOGIN") {
        let early = opts.has("sasl-ir") || talk.flags & EARLY != 0;
        let early = early.then_some(usize::MAX);
        let tag = Vec::new();
        return login.prove(&offered, early, &mut Exchange { this, talk, tag });
    }
    let (user, password) = login.pair();
    let command = [b"LOGIN ", &atom(user)[..], b" ", &atom(password)].concat();
    let tag = say(talk, &command)?;
    match finish(this, talk, &tag, |_, _| Ok(()))? {
        Ok(()) => Ok(()),
        // The reference ends with the number that it has for a refusal.
        Err(_) => Err(failed(67, "Access denied. \x02".into())),
    }
}
/// Hear what the server can do. The result is its mechanisms.
fn abilities(this: &mut Try, talk: &mut Talk) -> Result<Vec<&'static str>> {
    let mut flags = talk.flags & KNOWN;
    let mut offered = Vec::new();
    let tag = say(talk, b"CAPABILITY")?;
    // A server that does not know the command has none of these.
    let _ = finish(this, talk, &tag, |_, line| {
        let text = line.to_ascii_uppercase();
        let mut words = text.split(u8::is_ascii_whitespace).skip(1);
        if words.next() != Some(b"CAPABILITY") {
            return Ok(());
        }
        for word in words {
            match word {
                b"STARTTLS" => flags |= TLS,
                b"SASL-IR" => flags |= EARLY,
                b"LOGINDISABLED" => flags |= NO_LOGIN,
                _ => {
                    let name = word.strip_prefix(b"AUTH=").and_then(sasl::known);
                    offered.extend(name.filter(|name| !offered.contains(name)));
                }
            }
        }
        Ok(())
    })?;
    talk.flags = flags;
    Ok(offered)
}

struct Exchange<'a, 'b, 'o> {
    this: &'a mut Try<'b, 'o>,
    talk: &'a mut Talk,
    tag: Vec<u8>,
}
impl Exchange<'_, '_, '_> {
    fn turn(&mut self) -> Result<Turn> {
        let end = reply(self.this, self.talk, &self.tag, |_, _| Ok(()))?;
        Ok(match end {
            End::Fine => Turn::Done,
            End::Refused(_) => Turn::Denied,
            End::More(text) => Turn::More(text),
        })
    }
}
impl sasl::Channel for Exchange<'_, '_, '_> {
    fn begin(&mut self, mechanism: &str, first: Option<&[u8]>) -> Result<Turn> {
        let mut line = [b"AUTHENTICATE ", mechanism.as_bytes()].concat();
        if let Some(first) = first {
            line.push(b' ');
            line.extend(first);
        }
        self.tag = say(self.talk, &line)?;
        self.turn()
    }
    fn answer(&mut self, text: &[u8]) -> Result<Turn> {
        self.talk.say(text)?;
        self.turn()
    }
    fn limit(&self) -> Option<Instant> {
        self.talk.limit()
    }
}

/// A text for a command, in quotes if it needs them.
fn atom(text: &[u8]) -> Vec<u8> {
    match text.iter().any(|b| b" (){%*]\"\\".contains(b)) {
        true => quoted(text),
        false => text.to_vec(),
    }
}
fn quoted(text: &[u8]) -> Vec<u8> {
    let mut out = vec![b'"'];
    for &byte in text {
        if matches!(byte, b'"' | b'\\') {
            out.push(b'\\');
        }
        out.push(byte);
    }
    out.push(b'"');
    out
}

/// What a URL names (RFC 5092 section 11).
#[derive(Default, PartialEq, Debug)]
struct Place {
    folder: Vec<u8>,
    validity: Option<Vec<u8>>,
    uid: Option<Vec<u8>>,
    index: Option<Vec<u8>>,
    section: Option<Vec<u8>>,
    partial: Option<Vec<u8>>,
    /// What to search for.
    query: Option<Vec<u8>>,
}
impl Place {
    fn read(target: &[u8]) -> Result<Self> {
        let (path, query) = split(target, b'?');
        let bare = |text: &[u8]| clean(text.strip_suffix(b"/").unwrap_or(text));
        let mut parts = path
            .strip_prefix(b"/")
            .unwrap_or(path)
            .split(|b| *b == b';');
        let mut place = Self {
            folder: bare(parts.next().unwrap_or_default())?,
            ..Self::default()
        };
        for part in parts {
            let (name, value) = split(part, b'=');
            let slot = match &name.to_ascii_uppercase()[..] {
                b"UIDVALIDITY" => &mut place.validity,
                b"UID" => &mut place.uid,
                b"MAILINDEX" => &mut place.index,
                b"SECTION" => &mut place.section,
                b"PARTIAL" => &mut place.partial,
                _ => return Err(URL),
            };
            if slot.is_some() || !part.contains(&b'=') {
                return Err(URL);
            }
            *slot = Some(bare(value)?);
        }
        if place.uid.is_none() && place.index.is_none() {
            place.query = Some(clean(query)?).filter(|query| !query.is_empty());
        }
        Ok(place)
    }
    /// The command for a message, if the URL names one.
    fn fetch(&self) -> Option<Vec<u8>> {
        let (kind, number) = match (&self.uid, &self.index) {
            (Some(uid), _) => (&b"UID FETCH "[..], uid),
            (None, Some(index)) => (&b"FETCH "[..], index),
            _ => return None,
        };
        let section = self.section.as_deref().unwrap_or_default();
        let mut out = [kind, number, b" BODY[", section, b"]"].concat();
        if let Some(partial) = &self.partial {
            out.extend([b"<", &partial[..], b">"].concat());
        }
        Some(out)
    }
}

/// Open the mailbox of the URL unless the connection has it open.
fn select(this: &mut Try, talk: &mut Talk, place: &Place) -> Result<()> {
    if talk.folder.as_ref().is_some_and(|(folder, validity)| {
        *folder == place.folder && (place.validity.is_none() || *validity == place.validity)
    }) {
        return Ok(());
    }
    talk.folder = None;
    let tag = say(talk, &[b"SELECT ", &atom(&place.folder)[..]].concat())?;
    let mut validity = None;
    let end = finish(this, talk, &tag, |_, line| {
        const NAME: &[u8] = b"* OK [UIDVALIDITY ";
        let rest = line.get(NAME.len()..).unwrap_or_default();
        if line[..line.len() - rest.len()].eq_ignore_ascii_case(NAME) {
            validity = Some(split(rest, b']').0.to_vec());
        }
        Ok(())
    })?;
    if end.is_err() {
        return Err(failed(67, "Select failed".into()));
    }
    let asked = place.validity.as_ref();
    if asked.is_some_and(|asked| validity.as_ref().is_some_and(|own| own != asked)) {
        return Err(failed(78, "Mailbox UIDVALIDITY has changed".into()));
    }
    talk.folder = Some((place.folder.clone(), validity));
    Ok(())
}

/// The commands that leave the mailbox of the connection open (RFC 9051 sections
/// 6.3 and 6.4, and RFC 5256). Any other can open, close, or rename one, and the
/// reference sends what comes next to the wrong mailbox then.
const STAYS: [&[u8]; 14] = [
    b"CAPABILITY",
    b"CHECK",
    b"COPY",
    b"EXPUNGE",
    b"FETCH",
    b"LIST",
    b"LSUB",
    b"MOVE",
    b"NOOP",
    b"SEARCH",
    b"SORT",
    b"STATUS",
    b"STORE",
    b"UID",
];

/// Commands without a mail: that of -X, or what the URL names. The inner
/// result is about a refusal after which the session goes on.
fn ask(this: &mut Try, url: &Url, talk: &mut Talk) -> Result<Result<()>> {
    let place = Place::read(&url.target)?;
    let own = this.opts.get("request").map(clean).transpose()?;
    if !place.folder.is_empty() {
        let message = place.fetch().filter(|_| own.is_none());
        if own.is_some() || message.is_some() || place.query.is_some() {
            select(this, talk, &place)?;
        }
        if let Some(message) = message {
            return fetch(this, talk, &message);
        }
    }
    let command = match (own, &place.query) {
        (Some(own), _) => {
            let word = split(&own, b' ').0.to_ascii_uppercase();
            if !STAYS.contains(&&word[..]) {
                // The next transfer opens its own mailbox again.
                talk.folder = None;
            }
            // As in the reference, everything is a part of the reply to some
            // commands, and the reply to others can only have their name.
            let every = [
                &b"EXAMINE"[..],
                b"EXPUNGE",
                b"GETQUOTAROOT",
                b"LSUB",
                b"NOOP",
                b"SEARCH",
                b"SELECT",
                b"UID",
            ];
            return match &word[..] {
                word if every.contains(&word) => show(this, talk, &own, None),
                b"STORE" => show(this, talk, &own, Some(b"FETCH")),
                word => show(this, talk, &own, Some(word)),
            };
        }
        (None, Some(query)) if !place.folder.is_empty() => {
            let command = [b"SEARCH ", &query[..]].concat();
            return show(this, talk, &command, Some(b"SEARCH"));
        }
        _ if place.folder.is_empty() => b"LIST \"\" *".to_vec(),
        _ => [b"LIST ", &quoted(&place.folder)[..], b" *"].concat(),
    };
    show(this, talk, &command, Some(b"LIST"))
}
/// Send a command, and write the lines of the reply that are about `word`.
fn show(
    this: &mut Try,
    talk: &mut Talk,
    command: &[u8],
    word: Option<&[u8]>,
) -> Result<Result<()>> {
    let tag = say(talk, command)?;
    let head = this.opts.has("head");
    let end = finish(this, talk, &tag, |this, line| {
        let own = untagged(line).map(about).unwrap_or_default();
        if !word.is_none_or(|word| own.eq_ignore_ascii_case(word)) {
            return Ok(());
        }
        if head {
            return Err(WEIRD);
        }
        talk::pass(this, line)
    })?;
    match end {
        Ok(()) => Ok(Ok(())),
        Err(_) => Err((21, "Quote command returned error")),
    }
}

/// Whether a line has a part of a message, and not only what else is new about
/// one, such as its flags. A server can tell that at any time (RFC 9051 section
/// 7.5.2), and the reference takes it for the message.
fn holds(line: &[u8]) -> bool {
    let text = untagged(line).unwrap_or_default().to_ascii_uppercase();
    about(&text) == b"FETCH" && text.windows(5).any(|part| part == b"BODY[")
}
/// Fetch a message, or a part of one.
fn fetch(this: &mut Try, talk: &mut Talk, command: &[u8]) -> Result<Result<()>> {
    let tag = say(talk, command)?;
    let line = loop {
        let line = talk.line(this)?;
        if ended(&line, &tag).is_some() {
            return Err(MISSING);
        }
        if holds(&line) {
            break line;
        }
        if let Some(text) = untagged(&line) {
            past(this, talk, text)?;
        }
    };
    let Some(size) = literal(&line) else {
        return Err(failed(8, "Failed to parse FETCH response.".into()));
    };
    trace::info(&format!("Found {size} bytes to download"));
    if this.opts.has("head") {
        return Err(WEIRD);
    }
    talk.body(this, size)?;
    // The line goes on after the message.
    let line = talk.line(this)?;
    through(this, talk, &line)?;
    let end = finish(this, talk, &tag, |_, _| Ok(()))?;
    Ok(end.map_err(|_| WEIRD))
}

/// The flags of --upload-flags, in the order of the command.
const FLAGS: [(&[u8], &str); 5] = [
    (b"answered", "\\Answered"),
    (b"deleted", "\\Deleted"),
    (b"draft", "\\Draft"),
    (b"flagged", "\\Flagged"),
    (b"seen", "\\Seen"),
];
/// Read a list such as "flagged,-seen". The result is which flags it sets.
pub(crate) fn flags(list: &[u8]) -> Option<Vec<(usize, bool)>> {
    let one = |word: &[u8]| {
        let name = word.strip_prefix(b"-").unwrap_or(word);
        let at = FLAGS.iter().position(|(own, _)| *own == name)?;
        Some((at, name.len() == word.len()))
    };
    list.split(|b| *b == b',').map(one).collect()
}
fn marks(opts: &Options) -> String {
    // A mail that the user sends is no news.
    let mut set = [false, false, false, false, true];
    for (at, on) in opts.all("upload-flags").filter_map(flags).flatten() {
        set[at] = on;
    }
    let names = FLAGS.iter().zip(set).filter(|(_, on)| *on);
    let names: Vec<_> = names.map(|((_, name), _)| *name).collect();
    match names.is_empty() {
        true => String::new(),
        false => format!("({}) ", names.join(" ")),
    }
}
/// Put a mail into a mailbox (RFC 9051 section 6.3.12).
fn append(this: &mut Try, url: &Url, talk: &mut Talk) -> Result<Result<()>> {
    const REFUSED: Error = (25, "Upload failed (at start/before it took off)");
    let Some(body) = this.body else {
        return Ok(Ok(()));
    };
    let place = Place::read(&url.target)?;
    if place.folder.is_empty() {
        return Err(failed(3, "Cannot APPEND without a mailbox.".into()));
    }
    if this.put && body.asks {
        let text = "Cannot APPEND with unknown input file size";
        return Err(failed(25, text.into()));
    }
    let bytes = body.bytes.whole()?;
    let folder = atom(&place.folder);
    // The reference gives the size of the file even where --crlf adds bytes.
    let rest = format!(" {}{{{}}}", marks(this.opts), bytes.len());
    let tag = say(talk, &[b"APPEND ", &folder[..], rest.as_bytes()].concat())?;
    match reply(this, talk, &tag, |_, _| Ok(()))? {
        End::More(_) => {}
        _ => return Err(REFUSED),
    }
    meter::upload(Some(bytes.len() as u64));
    let mut rest = Some(bytes);
    talk.upload(this, |part| {
        part.extend(rest.take().iter().flat_map(|bytes| bytes.iter()));
        Ok(())
    })?;
    talk.say(b"")?;
    let end = finish(this, talk, &tag, |_, _| Ok(()))?;
    Ok(end.map_err(|_| REFUSED))
}

#[test]
fn urls() {
    let text = |text: &str| Some(text.as_bytes().to_vec());
    let read = |target: &str| Place::read(target.as_bytes());
    let place = read("/a%20b/;UIDVALIDITY=7;uid=3/;SECTION=1.MIME;PARTIAL=0.9?x").unwrap();
    assert_eq!(
        place,
        Place {
            folder: b"a b".to_vec(),
            validity: text("7"),
            uid: text("3"),
            section: text("1.MIME"),
            partial: text("0.9"),
            ..Place::default()
        }
    );
    assert_eq!(place.fetch(), text("UID FETCH 3 BODY[1.MIME]<0.9>"),);
    assert_eq!(read("/a?FROM%20x").unwrap().query, text("FROM x"));
    for bad in [
        "/a;X=1",
        "/a;UID",
        "/a;",
        "/a%0d%0ab",
        "/a;UID=1;UID=2",
        "/a?%0a",
    ] {
        assert_eq!(read(bad), Err(URL), "{bad}");
    }
}
#[test]
fn words() {
    for (text, want) in [
        ("ann", "ann"),
        ("", ""),
        ("a b", "\"a b\""),
        ("a\"\\", "\"a\\\"\\\\\""),
    ] {
        assert_eq!(atom(text.as_bytes()), want.as_bytes());
    }
    for (line, size) in [
        ("* 1 FETCH (BODY[] {12}\r\n", Some(12)),
        ("{0}", Some(0)),
        ("* 1 FETCH (BODY[] {}\r\n", None),
        ("* 1 FETCH (BODY[] {3+}\r\n", None),
        ("* 1 FETCH {99999999999999999999}\r\n", None),
        ("* OK\r\n", None),
    ] {
        assert_eq!(literal(line.as_bytes()), size, "{line}");
    }
    for (line, own) in [
        ("* 1 FETCH (UID 1 BODY[] {12}\r\n", true),
        ("* 1 fetch (body[TEXT]<0> {12}\r\n", true),
        ("* 7 FETCH (FLAGS (\\Seen))\r\n", false),
        ("* 7 EXISTS\r\n", false),
        ("* OK FETCH BODY[]\r\n", false),
    ] {
        assert_eq!(holds(line.as_bytes()), own, "{line}");
    }
    assert_eq!(flags(b"draft,-seen"), Some(vec![(2, true), (4, false)]));
    for bad in [&b""[..], b"Seen", b"seen,", b"+seen"] {
        assert_eq!(flags(bad), None);
    }
}
