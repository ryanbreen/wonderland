//! A message to send: its header, its text, and the way to sendmail(8).
use crate::{
    attach::{self, Attachment},
    mailbox::{self, Place},
    mime, run,
    settings::{Me, Settings},
    text::{self, is_named, shown, unfolded},
};
use bu_locale::charset::Charset;
use bu_time::{Timestamp, Zone};
use std::{
    fs::OpenOptions,
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

const SENDMAIL: &str = "/usr/sbin/sendmail";

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Name {
    pub text: Vec<u8>,
    /// The user typed it. A name from somebody's message can be neither a command nor a file.
    pub is_typed: bool,
}
impl Name {
    pub fn typed(text: &[u8]) -> Self {
        Self { text: unfolded(text), is_typed: true }
    }
}
/// Several names in one line, as the user sees them.
pub fn line(names: &[Name]) -> Vec<u8> {
    let has_blank = names.iter().any(|name| name.text.contains(&b' '));
    join(names, if has_blank { b", " } else { b" " })
}
fn join(names: &[Name], between: &[u8]) -> Vec<u8> {
    names.iter().map(|name| &name.text[..]).collect::<Vec<_>>().join(between)
}

#[derive(Default, Clone)]
pub struct Letter {
    pub from: Option<Vec<u8>>,
    pub to: Vec<Name>,
    pub cc: Vec<Name>,
    pub bcc: Vec<Name>,
    pub subject: Option<Vec<u8>>,
    pub reply_to: Option<Vec<u8>>,
    pub answers: Option<Vec<u8>>,
    /// Lines of `-a`.
    pub extra: Vec<Vec<u8>>,
    pub files: Vec<Attachment>,
    pub body: Vec<u8>,
}
impl Letter {
    /// The header as the user sees it, or as it is sent.
    pub fn header(&self, is_sent: bool) -> Vec<u8> {
        self.fields(is_sent, None)
    }
    /// With a boundary, the fields that tell of the text go to its part.
    fn fields(&self, is_sent: bool, boundary: Option<&str>) -> Vec<u8> {
        let mut out = Vec::new();
        // Text in no set that anybody knows goes as it is.
        let set = Some(charset(b"\xc3\xa9")).filter(|set| is_sent && Charset::parse(set).is_some());
        let mut put = |name: &str, value: &[u8]| {
            // A line end in a value would begin a field of its own.
            let field = unfolded(&[name.as_bytes(), b": ", value].concat());
            out.extend(coded(field, set.as_deref()));
            out.push(b'\n');
        };
        if let Some(from) = &self.from {
            put("From", from);
        }
        let names = |names: &[Name]| if is_sent { join(names, b", ") } else { line(names) };
        let mut put_names = |name, list: &[Name]| {
            if !list.is_empty() {
                put(name, &names(list));
            }
        };
        put_names("To", &self.to);
        if let Some(subject) = &self.subject {
            put("Subject", subject);
        }
        let mut put_names = |name, list: &[Name]| {
            if !list.is_empty() {
                put(name, &names(list));
            }
        };
        put_names("Cc", &self.cc);
        put_names("Bcc", &self.bcc);
        if let Some(address) = &self.reply_to {
            put("Reply-To", address);
        }
        for field in self.extra.iter().filter(|field| boundary.is_none() || !is_of_text(field)) {
            out.extend(coded(unfolded(field), set.as_deref()));
            out.push(b'\n');
        }
        if !self.extra.iter().any(|field| is_named(field, b"MIME-Version")) {
            out.extend(b"MIME-Version: 1.0\n");
        }
        match boundary {
            Some(boundary) => out.extend(format!("Content-Type: multipart/mixed; boundary=\"{boundary}\"\n").bytes()),
            None => out.extend(self.told_text()),
        }
        if let (true, Some(id)) = (is_sent, &self.answers) {
            out.extend([b"In-Reply-To: ", &unfolded(id)[..], b"\n"].concat());
        }
        out
    }
    /// What the header says of the text, unless the user has said it.
    fn told_text(&self) -> Vec<u8> {
        let kind = format!("text/plain; charset=\"{}\"", charset(&self.body));
        let all = [("Content-Type", &kind[..]), ("Content-Transfer-Encoding", "8bit")];
        let is_new = |name: &str| !self.extra.iter().any(|field| is_named(field, name.as_bytes()));
        all.iter().filter(|(name, _)| is_new(name)).flat_map(|(name, value)| format!("{name}: {value}\n").into_bytes()).collect()
    }
    pub fn text(&self) -> io::Result<Vec<u8>> {
        if self.files.is_empty() {
            return Ok([&self.header(true)[..], b"\n", &self.body].concat());
        }
        let mut random = [0; 16];
        bu_sys::random_bytes(&mut random)?;
        // No line of base64 can have this in it.
        let boundary = format!("=_{:032x}", u128::from_ne_bytes(random));
        let own = self.extra.iter().filter(|field| is_of_text(field)).map(|field| [&unfolded(field)[..], b"\n"].concat());
        let part = [&own.collect::<Vec<_>>().concat()[..], &self.told_text(), b"\n", &self.body].concat();
        let body = attach::joined(&part, &self.files, &boundary);
        Ok([&self.fields(true, Some(&boundary))[..], b"\n", &body].concat())
    }

    /// Put the members of aliases in, and each name once and in order.
    pub fn settle(&mut self, settings: &Settings) {
        let mut seen: Vec<Vec<u8>> = Vec::new();
        for list in [&mut self.to, &mut self.cc, &mut self.bcc] {
            let mut all = Vec::new();
            let names = list.drain(..).flat_map(|name| cut(name, settings));
            for name in names.filter(|name| !name.text.is_empty()) {
                for text in settings.expand(&name.text) {
                    let key = text.to_ascii_lowercase();
                    if !seen.contains(&key) {
                        seen.push(key);
                        all.push(Name { text: unfolded(&text), ..name });
                    }
                }
            }
            all.sort_by_key(|name| name.text.to_ascii_lowercase());
            *list = all;
        }
    }

    /// Hand it to sendmail, to the commands, and to the folders among the recipients, and keep
    /// the user's own copy. The answer is what went wrong. With `debug` this only tells what it would do.
    pub fn send(&self, settings: &Settings, me: &Me) -> Result<(), String> {
        if let Some(name) = settings.get("record").filter(|name| !name.is_empty()) {
            self.keep(settings, settings.file(me, name), 0o600, me)
                .map_err(|e| format!("cannot keep a copy in {}: {}", shown(name), bu_diag::file_error(&e)))?;
        }
        let mut posted = Self { files: Vec::new(), ..self.clone() };
        let mut trouble = None;
        if settings.has("expandaddr") {
            for list in [&mut posted.to, &mut posted.cc, &mut posted.bcc] {
                list.retain(|name| {
                    let done = match kind(name) {
                        Kind::Address => return true,
                        Kind::Command => self
                            .text()
                            .map_err(|e| format!("cannot write the message: {}", bu_diag::file_error(&e)))
                            .and_then(|text| pipe(settings, &name.text[1..], &text)),
                        Kind::Folder => self
                            .keep(settings, settings.file(me, &name.text), 0o666, me)
                            .map_err(|e| format!("{}: {}", shown(&name.text), bu_diag::file_error(&e))),
                    };
                    if let Err(e) = done {
                        trouble.get_or_insert(e);
                    }
                    false
                });
            }
        }
        if [&posted.to, &posted.cc, &posted.bcc].iter().any(|list| !list.is_empty()) {
            posted.files.clone_from(&self.files);
            posted.post(settings)?;
        }
        trouble.map_or(Ok(()), Err)
    }
    fn post(&self, settings: &Settings) -> Result<(), String> {
        let mut args = vec![b"-i".to_vec(), b"-t".to_vec()];
        if settings.has("verbose") {
            args.push(b"-v".to_vec());
        }
        if let Some(from) = &self.from {
            args.extend([b"-f".to_vec(), text::bare(from)]);
        }
        if settings.has("debug") {
            let mut line = String::from("Sendmail arguments: \"sendmail\"");
            for arg in &args {
                line += &format!(" \"{}\"", shown(arg));
            }
            bu_sys::println!("{line}");
            return Ok(());
        }
        let text = self.text().map_err(|e| format!("Can't send mail: {}", bu_diag::file_error(&e)))?;
        let program = settings.get("sendmail").filter(|path| !path.is_empty()).unwrap_or(SENDMAIL.as_bytes());
        let mut command = Command::new(bu_sys::os_str(program));
        command.args(args.iter().map(|arg| bu_sys::os_str(arg))).stdin(Stdio::piped());
        let trouble = |e: &io::Error| format!("Can't send mail: {}: {}", shown(program), bu_diag::file_error(e));
        let mut child = command.spawn().map_err(|e| trouble(&e))?;
        let written = child.stdin.take().map_or(Ok(()), |mut input| input.write_all(&text));
        let status = child.wait().map_err(|e| trouble(&e))?;
        match status.code() {
            Some(0) => written.map_err(|e| trouble(&e)),
            Some(code) => Err(format!("Can't send mail: sendmail process failed with error code {code}")),
            None => Err("Can't send mail: sendmail process was ended by a signal".into()),
        }
    }
    /// Add the message to a file of messages.
    fn keep(&self, settings: &Settings, path: PathBuf, mode: u32, me: &Me) -> io::Result<()> {
        if is_only_told(settings, "add the message to", path.as_os_str().as_encoded_bytes()) {
            return Ok(());
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(io::Error::other)?.as_secs() as i64;
        let zone = std::env::var_os("TZ").map(|name| name.to_string_lossy().into_owned());
        let zone = Zone::load(zone.as_deref()).unwrap_or_else(|_| Zone::utc());
        let date = Timestamp::new(now, 0).and_then(|now| zone.format(now, "%a %b %e %H:%M:%S %Y"));
        let date = date.map_err(|_| io::Error::other("the time cannot be shown"))?;
        let text = [b"From ", &me.name[..], b" ", date.as_bytes(), b"\n", &self.text()?[..]].concat();
        mailbox::add(&path, mode, Place::End, &separate(&text), &me.home)
    }
    /// Keep what cannot or shall not be sent.
    pub fn bury(&self, settings: &Settings, me: &Me, whole: bool) -> io::Result<()> {
        if settings.has("nosave") || self.body.is_empty() && !(whole && !self.files.is_empty()) {
            return Ok(());
        }
        let path = dead(settings, me);
        if is_only_told(settings, "add the message to", path.as_os_str().as_encoded_bytes()) {
            return Ok(());
        }
        let text = if whole { self.text()? } else { self.body.clone() };
        let mut file = OpenOptions::new().append(true).create(true).mode(0o600).open(path)?;
        file.write_all(&text)?;
        // Now this is the only copy. A device or a pipe has no such call.
        file.sync_all().or_else(|e| if e.kind() == io::ErrorKind::InvalidInput { Ok(()) } else { Err(e) })
    }
}
/// With `debug` nothing is sent, written, or run, and the user hears what would have been.
pub fn is_only_told(settings: &Settings, what: &str, whom: &[u8]) -> bool {
    let is_debug = settings.has("debug");
    if is_debug {
        bu_sys::println!("Would {what} \"{}\"", shown(whom));
    }
    is_debug
}
/// The names in one word of a command line, which are cut at commas for the sake of aliases, and at
/// blanks where nobody has a name beside the address. Commands and folders stay as they are.
fn cut(name: Name, settings: &Settings) -> Vec<Name> {
    let is_plain = !name.text.iter().any(|c| b"<(\"".contains(c));
    let parts = text::addresses(&name.text, is_plain);
    let has_blanks = || text::addresses(&name.text, false).len() < parts.len();
    let is_list = || parts.iter().any(|part| settings.aliases.contains_key(part)) || has_blanks();
    if name.is_typed && matches!(kind(&name), Kind::Address) && is_list() {
        return parts.iter().map(|part| Name::typed(part)).collect();
    }
    vec![name]
}
pub fn dead(settings: &Settings, me: &Me) -> PathBuf {
    match settings.either("DEAD") {
        Some(path) => settings.file(me, &path),
        None => me.home.join("dead.letter"),
    }
}
/// A message as it is in a file of messages: no line of its text looks like the start of
/// another one, and an empty line ends it.
pub fn separate(message: &[u8]) -> Vec<u8> {
    let parts = text::Parts::of(message);
    let mut out = message[..message.len() - parts.body.len()].to_vec();
    out.extend(quoted(parts.body));
    if !out.ends_with(b"\n") {
        out.push(b'\n');
    }
    if !out.ends_with(b"\n\n") {
        out.push(b'\n');
    }
    out
}
pub fn quoted(body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 1);
    let (mut at, mut done) = (0, 0);
    for line in text::lines(body) {
        if line.starts_with(b"From ") {
            out.extend_from_slice(&body[done..at]);
            out.push(b'>');
            done = at;
        }
        at += line.len();
    }
    out.extend_from_slice(&body[done..]);
    out
}
enum Kind {
    Address,
    Command,
    Folder,
}
fn kind(name: &Name) -> Kind {
    let text = &name.text;
    if !name.is_typed {
        return Kind::Address;
    }
    match text.first() {
        Some(b'|') => Kind::Command,
        Some(b'+') => Kind::Folder,
        _ if text.contains(&b'/') && !text.iter().any(|c| b"!%@".contains(c)) => Kind::Folder,
        _ => Kind::Address,
    }
}
fn pipe(settings: &Settings, command: &[u8], text: &[u8]) -> Result<(), String> {
    if is_only_told(settings, "give the message to", command) {
        return Ok(());
    }
    let trouble = |why: String| format!("{}: {why}", shown(command));
    match run::filter(settings, command, text, Stdio::inherit()) {
        Ok((status, _)) if status.success() => Ok(()),
        Ok((status, _)) => Err(trouble(run::end(status))),
        Err(e) => Err(trouble(bu_diag::file_error(&e))),
    }
}
/// A field that tells of the text and not of the message.
fn is_of_text(field: &[u8]) -> bool {
    is_named(field, b"Content-Type") || is_named(field, b"Content-Transfer-Encoding")
}
/// A field as it is sent, where text that is more than ASCII is encoded.
fn coded(field: Vec<u8>, set: Option<&str>) -> Vec<u8> {
    let (Some(set), Some(name)) = (set, text::name(&field)) else { return field };
    let Some(is_list) = mime::is_coded(&field) else { return field };
    let (name, value) = field.split_at(name.len() + 1);
    let value = match is_list {
        false => mime::encoded(value, set),
        true if value.is_ascii() => return field,
        true => {
            let all: Vec<_> = text::addresses(value, false).iter().map(|one| mime::encoded_address(one, set)).collect();
            [b" ", &all.join(&b", "[..])[..]].concat()
        }
    };
    [name, &value].concat()
}
/// The character set of the terminal. Where the locale names none, it is UTF-8.
pub fn terminal() -> Charset {
    Charset::parse(&charset(b"\xc3\xa9")).unwrap_or(Charset::Utf8)
}
/// The character set that the locale names. Text that is more than ASCII says so itself.
fn charset(body: &[u8]) -> String {
    let set = ["LC_ALL", "LC_CTYPE", "LANG"]
        .into_iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|value| !value.is_empty())
        .unwrap_or_default();
    let set = set.split('@').next().unwrap_or_default();
    match set.split_once('.') {
        Some((_, name)) if name.eq_ignore_ascii_case("utf8") || name.eq_ignore_ascii_case("utf-8") => "UTF-8".into(),
        Some((_, name)) if !name.is_empty() && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') => {
            name.to_ascii_uppercase()
        }
        _ if !body.is_ascii() && std::str::from_utf8(body).is_ok() => "UTF-8".into(),
        _ => "ANSI_X3.4-1968".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(text: &str) -> Vec<Name> {
        text.split(' ').map(|name| Name::typed(name.as_bytes())).collect()
    }

    #[test]
    fn no_value_begins_another_field() {
        let letter = Letter {
            to: vec![Name { text: b"ben\nBcc: eve".to_vec(), is_typed: false }],
            subject: Some(b"a\r\nTo: eve\n\nbody".to_vec()),
            extra: vec![b"X: y\nBcc: eve".to_vec()],
            answers: Some(b"<1@x>\nBcc: eve".to_vec()),
            reply_to: Some(b"a\nBcc: eve".to_vec()),
            ..Letter::default()
        };
        let text = letter.header(true);
        let fields: Vec<_> = text::Parts::of(&text).fields.iter().filter_map(|field| text::name(field)).collect();
        let wanted = "To Subject Reply-To X MIME-Version Content-Type Content-Transfer-Encoding In-Reply-To";
        assert_eq!(fields, wanted.split(' ').map(str::as_bytes).collect::<Vec<_>>());
    }

    #[test]
    fn each_name_gets_the_message_once() {
        let mut settings = Settings::default();
        settings.aliases.insert(b"team".to_vec(), vec![b"dan".to_vec(), b"ben".to_vec()]);
        let mut letter = Letter { to: names("team Zoe"), cc: names("BEN carl"), ..Letter::default() };
        letter.settle(&settings);
        assert_eq!((line(&letter.to), line(&letter.cc)), (b"ben dan Zoe".to_vec(), b"carl".to_vec()));
    }

    #[test]
    fn a_word_with_several_names_is_cut_for_aliases() {
        let mut settings = Settings::default();
        settings.aliases.insert(b"team".to_vec(), vec![b"dan".to_vec(), b"ben".to_vec()]);
        for (given, wanted) in [
            ("team,carl", "ben, carl, dan"),
            ("ann ben", "ann, ben"),
            // What sendmail understands as it is stays.
            ("ann,ben", "ann,ben"),
            ("Eve Adams <e@x>, team", "ben, dan, Eve Adams <e@x>"),
            ("|cat a, team", "|cat a, team"),
        ] {
            let mut letter = Letter { cc: vec![Name::typed(given.as_bytes())], ..Letter::default() };
            letter.settle(&settings);
            assert_eq!(join(&letter.cc, b", "), wanted.as_bytes());
        }
    }

    /// A stranger's address in a reply runs nothing and writes nothing.
    #[test]
    fn only_typed_names_are_commands_and_folders() {
        for text in ["|rm x", "+x", "/tmp/x"] {
            let mut name = Name::typed(text.as_bytes());
            assert!(!matches!(kind(&name), Kind::Address));
            name.is_typed = false;
            assert!(matches!(kind(&name), Kind::Address));
        }
        assert!(matches!(kind(&Name::typed(b"a/b@x")), Kind::Address));
    }

    #[test]
    fn a_kept_message_is_one_message() {
        let kept = separate(b"From a Mon Dec 28 09:15:00 2026\nA: b\n\nx\n\nFrom b Mon Dec 28 09:15:00 2026\nend");
        assert!(kept.ends_with(b"\n>From b Mon Dec 28 09:15:00 2026\nend\n\n"));
        assert_eq!(text::split(&kept).len(), 1);
    }
}
