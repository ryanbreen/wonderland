//! The commands, for a mailbox that is read or for a letter that is written.
use crate::{
    attach::{self, Attachment},
    input::{Input, Typed},
    letter::{self, Letter, Name},
    list::{self, sender, View, Which},
    mailbox::{self, Mailbox, Place},
    mime, run,
    settings::{mailbox_of, words, Me, Settings},
    text::{self, addresses, bare, cut, harmless, shown, Parts},
};
use bu_locale::charset::Charset;
use std::{
    borrow::Cow,
    ffi::OsStr,
    fs, io,
    io::{IsTerminal, Write},
    os::fd::AsFd,
    path::{Path, PathBuf},
    process::Stdio,
};

/// Why a command stopped.
pub enum Fail {
    /// Something that the user should know, on standard output as the answers are.
    Say(String),
    /// Trouble with a file or a program, on standard error.
    Tell(String),
    /// Nobody can read the answers any more.
    Output(io::Error),
}
type Done = Result<(), Fail>;
impl From<String> for Fail {
    fn from(text: String) -> Self {
        Self::Say(text)
    }
}
impl From<&str> for Fail {
    fn from(text: &str) -> Self {
        Self::Say(text.into())
    }
}
fn trouble(name: &[u8], error: &io::Error) -> Fail {
    Fail::Tell(format!("mail: {}: {}", shown(name), bu_diag::file_error(error)))
}
fn trouble_at(path: &Path, error: &io::Error) -> Fail {
    trouble(path.as_os_str().as_encoded_bytes(), error)
}

/// What happens after a command.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Then {
    Go,
    /// Leave, and write what this session did.
    Quit,
    /// Leave the mailbox as it is.
    Exit,
}

/// Where a command comes from.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Prompt,
    /// A file of commands before the mailbox is open.
    Start,
    /// `~:` in a letter.
    Letter,
}

/// What a command does to the messages that it is for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Do {
    Next,
    Print,
    PrintAll,
    PrintRaw,
    Parts,
    Detach,
    More,
    MoreAll,
    Top,
    From,
    Size,
    Edit,
    Visual,
    Delete,
    DeleteAndPrint,
    Undelete,
    Touch,
    Hold,
    Mbox,
    Unread,
    Save,
    Copy,
    Write,
    Pipe,
    Reply,
    ReplySender,
    // Commands that look at the mailbox, but at no list.
    Headers,
    Screen,
    Dot,
    Folder,
    Inc,
    Mail,
    Quit,
    // Commands that a letter and a file of commands can have too.
    Exit,
    Alias,
    Unalias,
    Alternates,
    Set,
    Unset,
    Ignore,
    Retain,
    SaveIgnore,
    SaveRetain,
    Shell,
    Escape,
    Cd,
    Echo,
    Folders,
    Source,
    If,
    Else,
    Endif,
    Help,
    List,
    Version,
    Comment,
}
/// The first name that starts with what was typed is the command.
const COMMANDS: &[(&str, Do)] = &[
    ("next", Do::Next),
    ("alias", Do::Alias),
    ("print", Do::Print),
    ("type", Do::Print),
    ("Type", Do::PrintAll),
    ("Print", Do::PrintAll),
    ("visual", Do::Visual),
    ("top", Do::Top),
    ("touch", Do::Touch),
    ("preserve", Do::Hold),
    ("delete", Do::Delete),
    ("dp", Do::DeleteAndPrint),
    ("dt", Do::DeleteAndPrint),
    ("undelete", Do::Undelete),
    ("unset", Do::Unset),
    ("unalias", Do::Unalias),
    ("mail", Do::Mail),
    ("mbox", Do::Mbox),
    ("pipe", Do::Pipe),
    ("|", Do::Pipe),
    ("more", Do::More),
    ("page", Do::More),
    ("More", Do::MoreAll),
    ("Page", Do::MoreAll),
    ("unread", Do::Unread),
    ("Unread", Do::Unread),
    ("!", Do::Escape),
    ("copy", Do::Copy),
    ("chdir", Do::Cd),
    ("cd", Do::Cd),
    ("save", Do::Save),
    ("source", Do::Source),
    ("set", Do::Set),
    ("shell", Do::Shell),
    ("version", Do::Version),
    ("group", Do::Alias),
    ("write", Do::Write),
    ("from", Do::From),
    ("file", Do::Folder),
    ("folder", Do::Folder),
    ("folders", Do::Folders),
    ("?", Do::Help),
    ("z", Do::Screen),
    ("headers", Do::Headers),
    ("help", Do::Help),
    ("=", Do::Dot),
    ("Reply", Do::ReplySender),
    ("Respond", Do::ReplySender),
    ("reply", Do::Reply),
    ("respond", Do::Reply),
    ("edit", Do::Edit),
    ("echo", Do::Echo),
    ("quit", Do::Quit),
    ("list", Do::List),
    ("xit", Do::Exit),
    ("exit", Do::Exit),
    ("size", Do::Size),
    ("hold", Do::Hold),
    ("if", Do::If),
    ("else", Do::Else),
    ("endif", Do::Endif),
    ("alternates", Do::Alternates),
    ("ignore", Do::Ignore),
    ("discard", Do::Ignore),
    ("retain", Do::Retain),
    ("saveignore", Do::SaveIgnore),
    ("savediscard", Do::SaveIgnore),
    ("saveretain", Do::SaveRetain),
    ("#", Do::Comment),
    ("inc", Do::Inc),
    ("new", Do::Unread),
    ("Show", Do::PrintRaw),
    ("parts", Do::Parts),
    ("detach", Do::Detach),
];
impl Do {
    fn needs_mailbox(self) -> bool {
        (self as u8) < Do::Exit as u8
    }
    /// It changes the mailbox, so a read-only one does not allow it.
    fn changes(self) -> bool {
        use Do::*;
        matches!(self, Edit | Visual | Delete | DeleteAndPrint | Undelete | Touch | Hold | Mbox | Unread)
    }
    /// It marks messages for something that can fail, and then the marks are as they were.
    fn takes_back(self) -> bool {
        use Do::*;
        matches!(self, Print | PrintAll | PrintRaw | More | MoreAll | Save | Copy | Write | Pipe | Reply | ReplySender)
    }
    /// Whether the exit status has to tell of this failure. A word that is wrong is only an answer
    /// at the prompt, as with the original, and work that was not done is more.
    fn counts(self, fail: &Fail) -> bool {
        use Do::*;
        match self {
            Save | Copy | Write | Pipe | Reply | ReplySender | Edit | Visual | Inc | Mail | Detach => true,
            _ => self.takes_back() && matches!(fail, Fail::Tell(_)),
        }
    }
}
const HELP: &str = "Commands for messages. Without a LIST they are for the current message:
  p LIST        print, with P also the header fields that are ignored (t, T)
  Show LIST     print as it came, with nothing decoded
  parts LIST    list the parts, such as files that are attached
  detach LIST DIR    save the attached files in the folder DIR
  n, + or -     go to the next message or the one before, and print it (or its number)
  f LIST, h, z  show the lines of the list: these, a screen of them, or the next one (z-)
  top LIST      print the first lines
  d LIST, u     delete, and take that back; dp deletes and prints the next one
  s LIST FILE   add to FILE, with c without a mark, and with w without the header
  r LIST, R     reply to the sender and all recipients, or to the sender alone
  m NAME...     write a message
  hold, mbox    keep in the mailbox, or move to your mbox at the end; U marks as unread
  e LIST, v     change with an editor
  | LIST CMD    give to a command of the shell
Other commands:
  fi FILE       go to another file: % your incoming mail, %USER, # the last one, & your mbox,
                +NAME in your folder; without FILE, say which one this is
  inc           look for new messages
  set, unset, alias, unalias, alternates, ignore, retain    settings, as in ~/.mailrc
  ! CMD, cd     run a command of the shell, and change the folder
  q             leave: what you have read goes to your mbox
  x             leave, and change nothing
A LIST has numbers, ranges (2-5), senders, /SUBJECT, * for all, $ for the last, and :n, :o,
:r, :u, and :d for new, old, read, unread, and deleted ones.
";
const ESCAPES: &str = "At the start of a line in a letter:
  ~t, ~c, ~b NAME...    more recipients, for copies, and for blind copies
  ~s SUBJECT, ~R ADDRESS, ~h    the subject, where replies go, or ask for the fields
  ~@ FILE...            attach files, or without a name list those that are
  ~r FILE (~<), ~d      put in a file, or dead.letter
  ~f LIST, ~m LIST      put in messages, with ~m shifted; ~F and ~M with their whole header
  ~e, ~v                change the letter with an editor
  ~p, ~w FILE           show it, or write it to a file
  ~! CMD, ~| CMD        run a command of the shell, or let it change the letter
  ~: CMD (~_)           a command of mail
  ~.                    the end
  ~q, ~x                give it up, with ~q kept in dead.letter
  ~~                    a line that starts with ~
";

pub struct Session {
    pub settings: Settings,
    pub me: Me,
    pub mailbox: Option<Mailbox>,
    pub input: Input,
    pub to_terminal: bool,
    /// The character set of the terminal.
    set: Charset,
    /// Something was not done, which the exit status tells.
    pub has_failed: bool,
    /// The current message.
    dot: usize,
    /// Whether the current message was shown or named, so that `next` goes on from it.
    has_begun: bool,
    /// The file before this one, for `#`.
    before: Option<PathBuf>,
    /// The last command of the shell, for `!!`.
    escaped: Vec<u8>,
    is_sending: bool,
    /// The lines between `if` and `endif`: whether they count.
    condition: Option<bool>,
}

impl Session {
    pub fn new(settings: Settings, me: Me, input: Input, is_sending: bool) -> Self {
        Self {
            settings,
            me,
            mailbox: None,
            input,
            to_terminal: io::stdout().is_terminal(),
            set: letter::terminal(),
            has_failed: false,
            dot: 0,
            has_begun: false,
            before: None,
            escaped: Vec::new(),
            is_sending,
            condition: None,
        }
    }

    // What the user sees.

    /// Text for the terminal, in its set.
    fn harmless(&self, text: &[u8]) -> Vec<u8> {
        match self.set {
            Charset::Utf8 => harmless(text),
            set => mime::write(set, &String::from_utf8_lossy(&harmless(mime::read(set, text).as_bytes()))),
        }
    }
    /// Write text. On a terminal, what is in a message gives it no commands.
    fn put(&mut self, text: &[u8]) -> Done {
        let safe;
        let text = if self.to_terminal {
            safe = self.harmless(text);
            &safe[..]
        } else {
            text
        };
        let mut out = bu_sys::DataOutput;
        for part in text.chunks(1 << 14) {
            if self.input.is_interrupted() {
                self.report(Fail::Say("Interrupt".into()))?;
                break;
            }
            out.write_all(part).map_err(Fail::Output)?;
        }
        Ok(())
    }
    fn say(&mut self, line: &str) -> Done {
        self.put(format!("{line}\n").as_bytes())
    }
    /// Tell the user why a command stopped, and pass on only what ends the program.
    pub fn report(&mut self, fail: Fail) -> Done {
        match fail {
            Fail::Say(line) => self.say(&line),
            Fail::Tell(line) => {
                bu_sys::eprintln!("{line}");
                Ok(())
            }
            output => Err(output),
        }
    }
    /// Write a text, page by page if a terminal is too short for it.
    fn show(&mut self, text: &[u8], is_paged: bool) -> Done {
        if self.to_terminal && !self.settings.has("debug") {
            let rows = self.rows();
            let limit = self.settings.has("crt").then(|| self.settings.number("crt").unwrap_or(rows));
            if is_paged || limit.is_some_and(|limit| text::lines(text).count() > limit) {
                let done = run::page(&self.settings, &self.harmless(text));
                self.input.is_interrupted();
                return done.map_err(|e| Fail::Tell(format!("mail: cannot show it: {}", bu_diag::file_error(&e))));
            }
        }
        self.put(text)
    }
    fn rows(&self) -> usize {
        let size = bu_sys::terminal::window_size(io::stdout().as_fd()).map_or(0, |size| size.ws_row);
        if size == 0 { 24 } else { size.into() }
    }
    fn columns(&self) -> usize {
        let size = bu_sys::terminal::window_size(io::stdout().as_fd()).map_or(0, |size| size.ws_col);
        if size == 0 { 80 } else { size.into() }
    }

    // The mailbox.

    pub fn open(&mut self, mailbox: Mailbox) -> Done {
        if let Some(note) = &mailbox.note {
            self.has_failed |= mailbox.is_read_only;
            self.report(Fail::Tell(format!("mail: {}: {note}", shown(mailbox.path.as_os_str().as_encoded_bytes()))))?;
        }
        let first = |fits: &dyn Fn(&mailbox::Message) -> bool| mailbox.messages.iter().position(fits);
        self.dot = first(&|message| message.is_new).or_else(|| first(&|message| !message.is_read)).unwrap_or(0);
        self.has_begun = false;
        self.mailbox = Some(mailbox);
        Ok(())
    }
    /// With `debug` nothing is written or run, and the user hears what would have been.
    fn is_only_told(&self, what: &str, whom: &[u8]) -> bool {
        letter::is_only_told(&self.settings, what, whom)
    }
    fn here(&self) -> Result<&Mailbox, Fail> {
        self.mailbox.as_ref().ok_or_else(|| "No appropriate messages".into())
    }
    fn select(&self, words: &[u8], which: Which) -> Result<Vec<usize>, Fail> {
        Ok(self.view()?.select(words, which)?)
    }
    fn view(&self) -> Result<View<'_>, Fail> {
        Ok(View { mailbox: self.here()?, dot: self.dot, searches_fields: self.settings.has("searchheaders"), set: self.set })
    }
    fn mark(&mut self, index: usize, set: impl FnOnce(&mut mailbox::Message)) {
        if let Some(message) = self.mailbox.as_mut().and_then(|mailbox| mailbox.messages.get_mut(index)) {
            set(message);
        }
    }
    fn mark_read(&mut self, index: usize) {
        self.dot = index;
        self.has_begun = true;
        self.mark(index, |message| (message.is_read, message.is_touched) = (true, true));
    }
    /// Which file this is, and how many messages are in it.
    pub fn banner(&mut self) -> Done {
        let mailbox = self.here()?;
        let count = |what: &str, fits: &dyn Fn(&mailbox::Message) -> bool| {
            match mailbox.messages.iter().filter(|message| fits(message)).count() {
                0 => (0, String::new()),
                count => (count, format!(" {count} {what}")),
            }
        };
        let (new, new_text) = count("new", &|message| message.is_new);
        let (unread, unread_text) = count("unread", &|message| !message.is_read);
        let line = [
            format!("\"{}\": {}", shown(&mailbox.shown), number(mailbox.messages.len(), "message")),
            new_text,
            if unread == new { String::new() } else { unread_text },
            count("deleted", &|message| message.is_deleted).1,
            count("saved", &|message| message.is_saved).1,
            if mailbox.is_read_only { " [Read only]".into() } else { String::new() },
        ];
        self.say(&line.concat())
    }
    /// The line of a message in the list.
    fn row(&self, index: usize) -> Result<Vec<u8>, Fail> {
        let mailbox = self.here()?;
        let (message, text) = (&mailbox.messages[index], mailbox.text(index));
        let mark = match message {
            _ if message.goes_to_mbox => 'M',
            _ if !message.is_read && message.is_new => 'N',
            _ if !message.is_read => 'U',
            _ if message.is_saved => '*',
            _ if message.is_held => 'P',
            _ => ' ',
        };
        let dot = if index == self.dot { '>' } else { ' ' };
        let parts = Parts::of(text);
        let from = harmless(&sender(text));
        let (from, width) = cut(&from, 17);
        let date = text::envelope(parts.envelope).map_or(&b""[..], |(_, date)| &date[..date.len().min(16)]);
        let mut row = format!("{dot}{mark}{:3} ", index + 1).into_bytes();
        row.extend_from_slice(from);
        row.resize(row.len() + 19 - width, b' ');
        row.extend(format!("{:16} {:4}/{:<5} ", String::from_utf8_lossy(date), message.lines, text.len()).bytes());
        let used = row.len() - from.len() + width;
        let subject = mime::value_of(&parts, "Subject", self.set).unwrap_or_default();
        let subject = if self.to_terminal { self.harmless(&subject) } else { subject };
        row.extend_from_slice(cut(&subject, self.columns().max(used + 1) - used).0);
        row.push(b'\n');
        Ok(row)
    }
    /// The screen of the list that has the current message in it, or one that comes `steps`
    /// screens later. `near` is the message to look for in place of the current one.
    pub fn headers(&mut self, near: Option<usize>, steps: isize) -> Done {
        let mailbox = self.here()?;
        let present: Vec<_> = (0..mailbox.messages.len()).filter(|index| Which::Present.fits(mailbox, *index)).collect();
        if present.is_empty() {
            return Err("No applicable messages".into());
        }
        let rows = self.settings.number("screen").filter(|rows| *rows > 0).unwrap_or(self.rows().saturating_sub(4).max(1));
        let place = present.iter().position(|index| *index >= near.unwrap_or(self.dot)).unwrap_or(present.len() - 1);
        let page = place / rows;
        let wanted = page.checked_add_signed(steps).ok_or("On first screenful of messages")?;
        let part = present.chunks(rows).nth(wanted).ok_or("On last screenful of messages")?;
        if steps != 0 {
            self.dot = part[0];
        }
        let text = part.iter().map(|index| self.row(*index)).collect::<Result<Vec<_>, _>>()?.concat();
        self.put(&text)
    }
    /// The whole list.
    pub fn list_all(&mut self) -> Done {
        let count = self.here()?.messages.len();
        let rows = (0..count).map(|index| self.row(index)).collect::<Result<Vec<_>, _>>()?;
        self.put(&rows.concat())
    }
    fn text_of(&self, index: usize, how: How) -> Result<Vec<u8>, Fail> {
        let text = self.here()?.stored(index, false, &|_| true);
        let parts = Parts::of(&text);
        let keeps = |name: &[u8]| how != How::Read || self.settings.shown.keeps(name);
        let fields = parts.fields.iter().filter(|field| text::name(field).is_none_or(keeps));
        let show = |field| if how == How::Raw { Cow::Borrowed(field) } else { mime::field(field, self.set) };
        let fields = fields.map(|field| show(field)).collect::<Vec<_>>().concat();
        let look = mime::Look { set: self.set, columns: self.columns(), keeps: &keeps };
        let body = if how == How::Raw { None } else { mime::body(&text, &look) };
        let body = body.unwrap_or_else(|| letter::quoted(parts.body));
        Ok([parts.envelope, &fields, b"\n", &body].concat())
    }

    /// Write what this session did, and say what went where.
    pub fn close(&mut self) -> Done {
        let done = self.settle_mailbox();
        self.has_failed |= done.is_err();
        done
    }
    fn settle_mailbox(&mut self) -> Done {
        let Some(mailbox) = &self.mailbox else { return Ok(()) };
        if mailbox.is_read_only || mailbox.messages.is_empty() {
            return Ok(());
        }
        let (has_hold, keeps_saved) = (self.settings.has("hold"), self.settings.has("keepsave"));
        let (mut kept, mut moved) = (Vec::new(), Vec::new());
        let mut is_changed = false;
        for (index, message) in mailbox.messages.iter().enumerate() {
            let is_moved = message.goes_to_mbox || message.is_touched && !has_hold && !message.is_held;
            if message.is_deleted || mailbox.is_incoming && message.is_saved && !keeps_saved {
                is_changed = true;
                kept.push(None);
            } else if mailbox.is_incoming && is_moved {
                let text = mailbox.stored(index, true, &|name| self.settings.saved.keeps(name));
                moved.push(letter::separate(&text));
                kept.push(None);
            } else {
                let text = mailbox.stored(index, true, &|_| true);
                is_changed |= mailbox.is_changed(index, &text);
                kept.push(Some(text));
            }
        }
        let left = kept.iter().flatten().count();
        let mbox = self.settings.mbox(&self.me);
        let is_same = |a: &Path, b: &Path| {
            use std::os::unix::fs::MetadataExt;
            let id = |path| fs::metadata(path).map(|known| (known.dev(), known.ino())).ok();
            id(a).is_some_and(|a| Some(a) == id(b))
        };
        if !moved.is_empty() && is_same(&mbox, &mailbox.path) {
            return Err(Fail::Tell("mail: your mbox is the mailbox itself, so it stays as it is".into()));
        }
        let mut lines = Vec::new();
        let (count, is_grown) = (moved.len(), mailbox.has_grown());
        if is_changed || count > 0 {
            if self.is_only_told("write", mailbox.path.as_os_str().as_encoded_bytes()) {
                return Ok(());
            }
            let mut failed = None;
            let first = || {
                let place = if self.settings.has("append") { Place::End } else { Place::Start };
                mailbox::add(&mbox, 0o600, place, &moved.concat(), &self.me.home).map_err(|e| {
                    failed = Some(trouble_at(&mbox, &e));
                    io::ErrorKind::Other.into()
                })
            };
            let done = mailbox.replace(&kept, if count > 0 { Some(Box::new(first)) } else { None });
            if let Some(failed) = failed {
                return Err(failed);
            }
            done.map_err(|e| trouble_at(&mailbox.path, &e))?;
        }
        if is_grown {
            lines.push("New mail has arrived.".into());
        }
        if mailbox.is_incoming {
            if count > 0 {
                lines.push(format!("Saved {} in {}", number(count, "message"), shown(mbox.as_os_str().as_encoded_bytes())));
            }
            if left > 0 {
                let path = shown(&mailbox.name);
                lines.push(format!("Held {} in {path}", number(left, "message")));
            }
        } else if is_changed {
            let what = if left == 0 { "truncated" } else { "complete" };
            lines.push(format!("\"{}\" {what}", shown(&mailbox.name)));
        }
        for line in lines {
            self.say(&line)?;
        }
        Ok(())
    }

    // The commands.

    /// Read the commands of a file until one fails.
    pub fn source(&mut self, path: &Path, from: Source) -> Result<Then, Fail> {
        let text = fs::read(path).map_err(|e| trouble_at(path, &e))?;
        self.commands(&text, from)
    }
    pub fn commands(&mut self, text: &[u8], from: Source) -> Result<Then, Fail> {
        let outer = self.condition.take();
        let done = self.each_line(text, from);
        self.condition = outer;
        done
    }
    fn each_line(&mut self, text: &[u8], from: Source) -> Result<Then, Fail> {
        let mut joined = Vec::new();
        for line in text.split(|c| *c == b'\n') {
            joined.extend_from_slice(line);
            if joined.last() == Some(&b'\\') {
                joined.pop();
                continue;
            }
            let line = std::mem::take(&mut joined);
            if line.trim_ascii().is_empty() {
                continue;
            }
            let then = self.command(&line, from)?;
            if then != Then::Go {
                return Ok(then);
            }
        }
        Ok(Then::Go)
    }
    /// Read commands until the user leaves.
    pub fn talk(&mut self) -> Result<Then, Fail> {
        let (mut line, mut ends) = (Vec::new(), 0);
        loop {
            if self.settings.has("autoinc") && self.mailbox.as_ref().is_some_and(Mailbox::has_grown) {
                let dot = self.dot;
                let done = self.command(b"inc", Source::Prompt).map(drop);
                done.or_else(|e| self.report(e))?;
                self.dot = dot;
            }
            if self.input.is_interactive && line.is_empty() {
                self.put(b"& ")?;
            }
            match self.input.line() {
                Ok(Typed::Line(typed)) => line.extend(typed),
                Ok(Typed::Interrupt) => {
                    self.say("Interrupt")?;
                    line.clear();
                    continue;
                }
                Ok(Typed::End) if self.settings.has("ignoreeof") && self.input.is_terminal && ends < 25 => {
                    self.say("Use \"quit\" to quit.")?;
                    ends += 1;
                    continue;
                }
                Ok(Typed::End) => return Ok(Then::Quit),
                // Nobody asked for anything more.
                Ok(Typed::Hangup) => return Ok(Then::Exit),
                Err(e) => return Err(Fail::Tell(format!("mail: standard input: {}", bu_diag::file_error(&e)))),
            }
            ends = 0;
            if line.last() == Some(&b'\\') {
                line.pop();
                continue;
            }
            let done = self.command(&std::mem::take(&mut line), Source::Prompt);
            match done {
                Ok(Then::Go) => (),
                Ok(then) => return Ok(then),
                Err(e) => self.report(e)?,
            }
        }
    }
    pub fn command(&mut self, line: &[u8], from: Source) -> Result<Then, Fail> {
        let line = line.trim_ascii();
        let end = match line.first() {
            Some(b'!' | b'|' | b'#' | b'?' | b'=') => 1,
            _ => line.iter().position(|c| b" \t0123456789$^.:/-+*'\"".contains(c)).unwrap_or(line.len()),
        };
        let (word, rest) = line.split_at(end);
        let rest = rest.trim_ascii();
        let found = match word {
            b"" => Some(&COMMANDS[0]),
            _ => COMMANDS.iter().find(|(name, _)| name.as_bytes().starts_with(word)),
        };
        let what = found.map(|(_, what)| *what);
        if self.condition == Some(false) && !matches!(what, Some(Do::Else | Do::Endif | Do::If)) {
            return Ok(Then::Go);
        }
        let Some((name, what)) = found else {
            return Err(format!("Unknown command: \"{}\"", shown(word)).into());
        };
        if what.needs_mailbox() && from != Source::Prompt {
            let when = if from == Source::Letter || self.is_sending { "while sending" } else { "before the mailbox is open" };
            return Err(format!("May not execute \"{name}\" {when}").into());
        }
        if what.changes() && self.mailbox.as_ref().is_some_and(|mailbox| mailbox.is_read_only) {
            return Err(format!("May not execute \"{name}\" -- message file is read only").into());
        }
        let mailbox = self.mailbox.as_ref().filter(|_| what.takes_back());
        let before = mailbox.map(|mailbox| mailbox.messages.iter().map(mailbox::Message::marks).collect::<Vec<_>>());
        self.execute(name, *what, rest, from).inspect_err(|fail| {
            self.has_failed |= what.counts(fail);
            let messages = self.mailbox.iter_mut().flat_map(|mailbox| &mut mailbox.messages);
            for (message, marks) in messages.zip(before.into_iter().flatten()) {
                message.set_marks(marks);
            }
        })
    }
    fn execute(&mut self, name: &str, what: Do, rest: &[u8], from: Source) -> Result<Then, Fail> {
        match what {
            Do::Next => self.next(rest)?,
            Do::Print => self.print(rest, How::Read, false)?,
            Do::PrintAll => self.print(rest, How::Whole, false)?,
            Do::PrintRaw => self.print(rest, How::Raw, false)?,
            Do::Parts => self.parts(rest)?,
            Do::Detach => self.detach(rest)?,
            Do::More => self.print(rest, How::Read, true)?,
            Do::MoreAll => self.print(rest, How::Whole, true)?,
            Do::Top => self.top(rest)?,
            Do::From => {
                let list = self.select(rest, Which::Present)?;
                let rows = list.iter().map(|index| self.row(*index)).collect::<Result<Vec<_>, _>>()?;
                self.put(&rows.concat())?;
                self.dot = list.last().copied().unwrap_or(self.dot);
            }
            Do::Size => {
                for index in self.select(rest, Which::Present)? {
                    let mailbox = self.here()?;
                    let line = format!("{}: {}/{}", index + 1, mailbox.messages[index].lines, mailbox.text(index).len());
                    self.say(&line)?;
                }
            }
            Do::Edit => self.edit(rest, false)?,
            Do::Visual => self.edit(rest, true)?,
            Do::Delete => {
                let is_ahead = self.delete(rest)?;
                if self.settings.has("autoprint") && is_ahead {
                    self.print(b"", How::Read, false)?;
                }
            }
            Do::DeleteAndPrint => match self.delete(rest)? {
                true => self.print(b"", How::Read, false)?,
                false => return Err("At EOF".into()),
            },
            Do::Undelete => {
                for index in self.select(rest, Which::Deleted)? {
                    self.dot = index;
                    self.mark(index, |message| message.is_deleted = false);
                }
                if self.settings.has("autoprint") {
                    self.print(b"", How::Read, false)?;
                }
            }
            Do::Touch => self.each(rest, |message| message.is_touched = true)?,
            Do::Hold => self.each(rest, |message| (message.is_held, message.goes_to_mbox) = (true, false))?,
            Do::Mbox => self.each(rest, |message| (message.is_held, message.goes_to_mbox) = (false, true))?,
            Do::Unread => self.each(rest, |message| (message.is_read, message.is_touched) = (false, false))?,
            Do::Save | Do::Copy | Do::Write => self.save(what, rest)?,
            Do::Pipe => self.pipe(rest)?,
            Do::Reply | Do::ReplySender => {
                let to_all = (what == Do::Reply) != self.settings.has("Replyall");
                self.reply(rest, to_all)?;
            }
            Do::Headers => {
                let near = if rest.is_empty() { None } else { Some(self.select(rest, Which::Present)?[0]) };
                self.headers(near, 0)?;
            }
            Do::Screen => {
                self.headers(None, match rest {
                    b"" | b"+" => 1,
                    b"-" => -1,
                    _ => return Err(format!("Unrecognized scrolling command \"{}\"", shown(rest)).into()),
                })?;
            }
            Do::Dot => {
                let index = self.select(rest, Which::Present)?[0];
                self.say(&(index + 1).to_string())?;
            }
            Do::Folder => self.folder(rest)?,
            Do::Inc => {
                let mailbox = self.mailbox.as_mut().ok_or("No appropriate messages")?;
                let before = mailbox.messages.len();
                match mailbox.take_new().map_err(|e| trouble_at(&mailbox.path, &e))? {
                    (0, 0) => self.say("No new mail.")?,
                    (0, odd) => {
                        self.say(&format!("No new mail. The last {odd} bytes of the file are no message, and stay in it."))?;
                    }
                    _ => {
                        self.dot = before;
                        self.has_begun = false;
                        self.banner()?;
                    }
                }
            }
            Do::Mail => {
                let to = addresses(rest, true).iter().map(|name| Name::typed(name)).collect();
                self.write(Letter { to, ..Letter::default() }, false)?;
            }
            Do::Quit => return Ok(Then::Quit),
            Do::Exit => return Ok(Then::Exit),
            Do::Alias => self.alias(rest)?,
            Do::Unalias => {
                for name in some(name, rest)? {
                    if self.settings.aliases.remove(&name).is_none() {
                        self.say(&format!("\"{}\": not a group", shown(&name)))?;
                    }
                }
            }
            Do::Alternates => {
                let names = words(rest)?;
                if names.is_empty() {
                    let all = self.settings.alternates.iter().map(|name| [name, &b" "[..]].concat());
                    let all = all.collect::<Vec<_>>().concat();
                    if !all.is_empty() {
                        self.put(&[&all[..], b"\n"].concat())?;
                    }
                } else {
                    self.settings.alternates = names;
                }
            }
            Do::Set => {
                let all = words(rest)?;
                if all.is_empty() {
                    let line = |(name, value): (&Vec<u8>, &Vec<u8>)| [name, &b"\t"[..], value, b"\n"].concat();
                    let text = self.settings.variables.iter().map(line).collect::<Vec<_>>().concat();
                    self.put(&text)?;
                }
                for word in all {
                    let at = word.iter().position(|c| *c == b'=');
                    let (name, value) = at.map_or((&word[..], &b""[..]), |at| (&word[..at], &word[at + 1..]));
                    if name.is_empty() {
                        return Err("Non-null variable name required".into());
                    }
                    self.settings.set(name, value);
                }
            }
            Do::Unset => {
                for name in some(name, rest)? {
                    if self.settings.variables.remove(&name).is_none() {
                        self.say(&format!("\"{}\": undefined variable", shown(&name)))?;
                    }
                }
            }
            Do::Ignore => self.fields(rest, |settings| &mut settings.shown.ignored, "ignored")?,
            Do::Retain => self.fields(rest, |settings| &mut settings.shown.retained, "retained")?,
            Do::SaveIgnore => self.fields(rest, |settings| &mut settings.saved.ignored, "ignored")?,
            Do::SaveRetain => self.fields(rest, |settings| &mut settings.saved.retained, "retained")?,
            Do::Shell => {
                let shell = self.settings.either("SHELL").unwrap_or_else(|| b"/bin/sh".to_vec());
                if self.is_only_told("run", &shell) {
                    return Ok(Then::Go);
                }
                let done = std::process::Command::new(bu_sys::os_str(&shell)).status();
                self.input.is_interrupted();
                done.map_err(|e| trouble(&shell, &e))?;
                self.say("")?;
            }
            Do::Escape => self.escape(rest)?,
            Do::Cd => {
                let folder = match &one(name, rest)?[..] {
                    [] => self.me.home.clone(),
                    [folder, ..] => self.settings.file(&self.me, folder),
                };
                std::env::set_current_dir(&folder).map_err(|e| trouble_at(&folder, &e))?;
            }
            Do::Echo => {
                let all: Vec<_> = words(rest)?.iter().map(|word| self.settings.path(&self.me, word)).collect();
                self.put(&[&all.join(&b' ')[..], b"\n"].concat())?;
            }
            Do::Folders => {
                let folder = self.settings.folder(&self.me).unwrap_or_else(|| ".".into());
                let lister = self.settings.either("LISTER").unwrap_or_else(|| b"ls".to_vec());
                if self.is_only_told("run", &lister) {
                    return Ok(Then::Go);
                }
                let mut command = std::process::Command::new(bu_sys::os_str(&lister));
                command.current_dir(&folder).status().map_err(|e| trouble_at(&folder, &e))?;
            }
            Do::Source => {
                let names = one(name, rest)?;
                let name = names.first().ok_or("source requires at least 1 arg(s)")?;
                return self.source(&self.settings.file(&self.me, name), from);
            }
            Do::If => {
                if self.condition.is_some() {
                    return Err("Illegal nested \"if\"".into());
                }
                let wanted = some(name, rest)?;
                self.condition = Some(match wanted[0].first() {
                    Some(b'r' | b'R') => !self.is_sending,
                    Some(b's' | b'S') => self.is_sending,
                    Some(b't' | b'T') => self.input.is_terminal,
                    _ => return Err(format!("Unrecognized if-keyword: \"{}\"", shown(&wanted[0])).into()),
                });
            }
            Do::Else => {
                let counts = self.condition.ok_or("\"Else\" without matching \"if\"")?;
                self.condition = Some(!counts);
            }
            Do::Endif => {
                self.condition.take().ok_or("\"Endif\" without matching \"if\"")?;
            }
            Do::Help => self.put(HELP.as_bytes())?,
            Do::List => {
                let names: Vec<_> = COMMANDS.iter().map(|(name, _)| *name).collect();
                let lines: Vec<_> = names.chunks(8).map(|names| names.join(", ")).collect();
                self.say(&format!("Commands are:\n{}", lines.join(",\n")))?;
            }
            Do::Version => self.say(&bu_diag::version_line("mail", env!("CARGO_PKG_VERSION")).to_string())?,
            Do::Comment => (),
        }
        Ok(Then::Go)
    }

    fn next(&mut self, rest: &[u8]) -> Done {
        let index = if rest.is_empty() {
            let is_here = !self.has_begun && self.here()?.messages.get(self.dot).is_some_and(|message| !message.is_deleted);
            match is_here {
                true => self.dot,
                false => match self.view()?.step(1, Which::Present) {
                    Ok(index) => index,
                    Err(_) if self.here()?.messages.is_empty() => return Err("No applicable messages".into()),
                    Err(_) => return Err("At EOF".into()),
                },
            }
        } else {
            let list = self.select(rest, Which::Present)?;
            list.iter().copied().find(|index| *index > self.dot).unwrap_or(list[0])
        };
        self.dot = index;
        self.print(b"", How::Read, false)
    }
    fn print(&mut self, rest: &[u8], how: How, is_paged: bool) -> Done {
        let list = self.select(rest, Which::Present)?;
        let mut text = Vec::new();
        for index in list {
            self.mark_read(index);
            if !self.settings.has("quiet") {
                text.extend(format!("Message {}:\n", index + 1).bytes());
            }
            text.extend(self.text_of(index, how)?);
            if text.len() > 1 << 20 && !self.to_terminal {
                self.put(&std::mem::take(&mut text))?;
            }
        }
        self.show(&text, is_paged)
    }
    fn top(&mut self, rest: &[u8]) -> Done {
        let count = self.settings.number("toplines").unwrap_or(5);
        let mut out = Vec::new();
        for (place, index) in self.select(rest, Which::Present)?.into_iter().enumerate() {
            if !self.settings.has("quiet") {
                out.extend(format!("Message {}:\n", index + 1).bytes());
            }
            if place > 0 {
                out.push(b'\n');
            }
            out.extend(text::lines(self.here()?.text(index)).take(count + 1).flatten());
            self.dot = index;
            self.has_begun = true;
        }
        self.put(&out)
    }
    fn each(&mut self, rest: &[u8], set: impl Fn(&mut mailbox::Message)) -> Done {
        for index in self.select(rest, Which::Present)? {
            self.dot = index;
            self.mark(index, &set);
        }
        Ok(())
    }
    /// Delete messages, and go to the next one that is left. Without one after them, it is the
    /// last one before them, and the answer is no.
    fn delete(&mut self, rest: &[u8]) -> Result<bool, Fail> {
        for index in self.select(rest, Which::Present)? {
            self.mark_read(index);
            self.mark(index, |message| {
                message.is_deleted = true;
                (message.is_saved, message.is_held, message.goes_to_mbox) = (false, false, false);
            });
        }
        let next = self.view()?.step(1, Which::Present).ok();
        let near = next.or_else(|| self.view().ok()?.step(-1, Which::Present).ok());
        self.dot = near.unwrap_or(self.dot);
        Ok(next.is_some())
    }
    fn edit(&mut self, rest: &[u8], is_visual: bool) -> Done {
        for index in self.select(rest, Which::Present)? {
            let is_message = |new: &[u8]| match text::envelope(text::lines(new).next().unwrap_or_default()) {
                Some(_) => Ok(()),
                None => Err("The first line of a message has to stay, so nothing is changed"),
            };
            let marks = self.here()?.messages[index].marks();
            self.mark_read(index);
            let text = self.here()?.stored(index, false, &|_| true);
            match self.change(&text, is_visual, &is_message) {
                Ok(None) => (),
                // An editor can leave what looks like the start of another message.
                Ok(Some(new)) => {
                    if let Some(mailbox) = &mut self.mailbox {
                        mailbox.edit(index, letter::separate(&new));
                    }
                }
                Err(e) => {
                    self.mark(index, |message| message.set_marks(marks));
                    return Err(e);
                }
            }
        }
        Ok(())
    }
    /// Let the user change a text with an editor.
    fn change(&mut self, text: &[u8], is_visual: bool, check: run::Check) -> Result<Option<Vec<u8>>, Fail> {
        let editor = run::editor(&self.settings, is_visual);
        if self.is_only_told("run", &editor) {
            return Ok(None);
        }
        let done = run::edit(&editor, text, check);
        self.input.is_interrupted();
        done.map_err(|e| Fail::Tell(format!("mail: {}", bu_diag::file_error(&e))))
    }
    fn save(&mut self, what: Do, rest: &[u8]) -> Done {
        let all = words(rest)?;
        let word = all.last().ok_or("No file specified.")?;
        // The list is what comes before the last word, as it was typed.
        let list = match all.len() {
            1 => &b""[..],
            _ => before_last(rest),
        };
        let list = self.select(list, Which::Present)?;
        let path = self.settings.file(&self.me, word);
        let mut out = Vec::new();
        for index in &list {
            // What is saved counts as read, and says so. The current message stays.
            self.mark(*index, |message| (message.is_read, message.is_touched) = (true, true));
            if what == Do::Write {
                let text = self.here()?.text(*index);
                let look = mime::Look { set: self.set, columns: 80, keeps: &|name| self.settings.shown.keeps(name) };
                let body = mime::body(text, &look).map_or(Cow::Borrowed(Parts::of(text).body), Cow::Owned);
                out.extend_from_slice(body.strip_suffix(b"\n\n").unwrap_or(body.strip_suffix(b"\n").unwrap_or(&body)));
                out.push(b'\n');
            } else {
                let text = self.here()?.stored(*index, false, &|name| self.settings.saved.keeps(name));
                out.extend(letter::separate(&text));
            }
        }
        let (is_old, name) = (path.exists(), path.as_os_str().as_encoded_bytes());
        if self.is_only_told("add messages to", name) {
            return Ok(());
        }
        let place = if what == Do::Write { Place::Text } else { Place::End };
        mailbox::add(&path, 0o666, place, &out, &self.me.home).map_err(|e| trouble_at(&path, &e))?;
        self.say(&format!("\"{}\" [{}]", shown(name), if is_old { "Appended" } else { "New file" }))?;
        for index in list {
            if what != Do::Copy {
                self.mark(index, |message| message.is_saved = true);
            }
        }
        Ok(())
    }
    /// List the parts of messages.
    fn parts(&mut self, rest: &[u8]) -> Done {
        let mut out = String::new();
        for index in self.select(rest, Which::Present)? {
            out.push_str(&format!("Message {}:\n", index + 1));
            for part in mime::Part::of(self.here()?.text(index)).leaves() {
                out.push_str(&format!("{:6} {}\n", part.number, part.told()));
            }
            self.dot = index;
        }
        self.put(&mime::write(self.set, &out))
    }
    /// Save what is attached to messages.
    fn detach(&mut self, rest: &[u8]) -> Done {
        let all = words(rest)?;
        let word = all.last().ok_or("No folder specified.")?;
        let list = if all.len() == 1 { &b""[..] } else { before_last(rest) };
        let list = self.select(list, Which::Present)?;
        let folder = self.settings.file(&self.me, word);
        if self.is_only_told("save files in", folder.as_os_str().as_encoded_bytes()) {
            return Ok(());
        }
        let mut lines = Vec::new();
        for index in list {
            for part in mime::Part::of(self.here()?.text(index)).files() {
                let path = attach::save(part, &folder).map_err(|e| trouble_at(&folder, &e))?;
                lines.push(format!("\"{}\" [New file]", shown(path.as_os_str().as_encoded_bytes())));
            }
            self.dot = index;
        }
        if lines.is_empty() {
            return Err("No files are attached.".into());
        }
        lines.iter().try_for_each(|line| self.say(line))
    }
    /// `| LIST COMMAND`, where the list is as long as the words can be a list.
    fn pipe(&mut self, rest: &[u8]) -> Done {
        let mut at = 0;
        loop {
            let left = &rest[at..];
            let start = at + left.len() - left.trim_ascii_start().len();
            let end = rest[start..].iter().position(u8::is_ascii_whitespace).map_or(rest.len(), |end| start + end);
            if start == end || !list::is_place(&rest[start..end]) && !rest[start..end].starts_with(b"/ ") {
                at = start;
                break;
            }
            at = end;
        }
        let (list, command) = rest.split_at(at);
        if command.is_empty() {
            return Err("No command specified.".into());
        }
        let mut text = Vec::new();
        for index in self.select(list, Which::Present)? {
            self.mark_read(index);
            text.extend(self.text_of(index, How::Raw)?);
        }
        if self.is_only_told("run", command) {
            return Ok(());
        }
        let done = run::filter(&self.settings, command, &text, Stdio::inherit());
        self.input.is_interrupted();
        match done {
            Ok((status, _)) if status.success() => Ok(()),
            Ok((status, _)) => Err(run::end(status).into()),
            Err(e) => Err(trouble(command, &e)),
        }
    }
    fn escape(&mut self, rest: &[u8]) -> Done {
        let mut command = rest.to_vec();
        if let Some(more) = rest.strip_prefix(b"!") {
            command = [&self.escaped, more].concat();
            self.put(&[b"!", &command[..], b"\n"].concat())?;
        }
        self.escaped.clone_from(&command);
        if self.is_only_told("run", &command) {
            return Ok(());
        }
        let status = run::shell(&self.settings, &command).status();
        self.input.is_interrupted();
        let status = status.map_err(|e| trouble(&command, &e))?;
        if !status.success() {
            self.say(&run::end(status))?;
        }
        self.say("!")
    }
    fn alias(&mut self, rest: &[u8]) -> Done {
        let all = words(rest)?;
        let line = |name: &[u8], members: &[Vec<u8>]| [name, b"\t ", &members.join(&b' '), b"\n"].concat();
        match &all[..] {
            [] => {
                let text = self.settings.aliases.iter().map(|(name, members)| line(name, members));
                let text = text.collect::<Vec<_>>().concat();
                self.put(&text)
            }
            [name] => match self.settings.aliases.get(name) {
                Some(members) => self.put(&line(name, members)),
                None => Err(format!("\"{}\": not a group", shown(name)).into()),
            },
            [name, members @ ..] => {
                let known = self.settings.aliases.entry(name.clone()).or_default();
                for member in members {
                    if !known.contains(member) {
                        known.insert(0, member.clone());
                    }
                }
                Ok(())
            }
        }
    }
    fn fields(
        &mut self,
        rest: &[u8],
        which: impl Fn(&mut Settings) -> &mut std::collections::BTreeSet<Vec<u8>>,
        what: &str,
    ) -> Done {
        let names = words(rest)?;
        let known = which(&mut self.settings);
        if !names.is_empty() {
            known.extend(names.iter().map(|name| name.to_ascii_lowercase()));
            return Ok(());
        }
        if known.is_empty() {
            return Err(format!("No fields currently being {what}.").into());
        }
        let text: Vec<_> = known.iter().map(|name| [name, &b"\n"[..]].concat()).collect();
        self.put(&text.concat())
    }
    /// Go to another file, once it is open and this one is written.
    fn folder(&mut self, rest: &[u8]) -> Done {
        let names = one("folder", rest)?;
        let Some(name) = names.first() else { return self.banner() };
        let next = self.find(name)?;
        self.close()?;
        // The file can be the same one, so it is read again after that.
        let note = next.note;
        let mut next = Mailbox::open(&next.path, next.shown, next.name, next.is_incoming, &self.me.home)
            .map_err(|e| trouble(name, &e))?;
        next.note = note.or(next.note);
        self.before = self.mailbox.take().map(|mailbox| mailbox.path);
        self.open(next)?;
        self.banner()?;
        if self.settings.has("noheader") || self.here()?.messages.is_empty() {
            return Ok(());
        }
        self.headers(None, 0)
    }
    /// Open the file that a word names.
    pub fn find(&self, word: &[u8]) -> Result<Mailbox, Fail> {
        let (path, is_incoming) = match word {
            b"%" => (self.me.mailbox(), true),
            b"#" => (self.before.clone().ok_or("No previous file")?, false),
            b"&" => (self.settings.mbox(&self.me), false),
            [b'%', user @ ..] => return self.incoming(user),
            _ => (self.settings.file(&self.me, word), false),
        };
        let name = path.as_os_str().as_encoded_bytes().to_vec();
        let is_incoming = is_incoming || path == self.me.mailbox();
        let is_special = matches!(word, b"%" | b"#" | b"&");
        let shown = if is_special { name.clone() } else { word.to_vec() };
        Mailbox::open(&path, shown, name, is_incoming, &self.me.home).map_err(|e| trouble_at(&path, &e))
    }
    /// Open the incoming mail of a user, or say that there is none.
    pub fn incoming(&self, user: &[u8]) -> Result<Mailbox, Fail> {
        let is_mine = user == self.me.name;
        if !is_mine && bu_sys::accounts::user(user).is_none() {
            return Err(Fail::Tell(format!("mail: \"{}\" is not a user of this system", shown(user))));
        }
        let path = if is_mine { self.me.mailbox() } else { mailbox_of(user) };
        let name = path.as_os_str().as_encoded_bytes().to_vec();
        match Mailbox::open(&path, name.clone(), name, true, &self.me.home) {
            Ok(mailbox) if !mailbox.messages.is_empty() || mailbox.note.is_some() => Ok(mailbox),
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(trouble_at(&path, &e)),
            _ => Err(Fail::Tell(format!("No mail for {}", shown(user)))),
        }
    }

    // Writing.

    fn is_me(&self, address: &[u8]) -> bool {
        let address = address.to_ascii_lowercase();
        let me = self.me.name.to_ascii_lowercase();
        let host = bu_sys::system_fields().map(|fields| fields[1].as_encoded_bytes().to_ascii_lowercase());
        address == me
            || host.is_ok_and(|host| address == [&me[..], b"@", &host].concat())
            || self.settings.alternates.iter().any(|name| name.eq_ignore_ascii_case(&address))
    }
    fn reply(&mut self, rest: &[u8], to_all: bool) -> Done {
        let list = self.select(rest, Which::Present)?;
        let [index] = list[..] else { return Err("Sorry, can't reply to multiple messages at once".into()) };
        self.mark_read(index);
        let text = self.here()?.text(index);
        let parts = Parts::of(text);
        let given = |names: Vec<Vec<u8>>| -> Vec<Name> {
            let names = names.into_iter().map(|name| text::unfolded(&name)).filter(|name| !name.is_empty());
            names.map(|text| Name { text, is_typed: false }).collect()
        };
        let bared = |field: &str| -> Vec<Vec<u8>> {
            addresses(&parts.field(field).unwrap_or_default(), false).iter().map(|one| bare(one)).collect()
        };
        let mut to = bared("Reply-To");
        if to.iter().all(Vec::is_empty) {
            to = vec![sender(text)];
        }
        let mut cc = Vec::new();
        if to_all {
            to.extend(bared("To").into_iter().filter(|name| !self.is_me(name)));
            cc.extend(bared("Cc").into_iter().filter(|name| !self.is_me(name)));
        }
        let subject = mime::value_of(&parts, "Subject", self.set).filter(|subject| !subject.is_empty()).map(|subject| {
            match subject.get(..3).is_some_and(|start| start.eq_ignore_ascii_case(b"re:")) {
                true => subject,
                false => [b"Re: ", &subject[..]].concat(),
            }
        });
        let answers = parts.field("Message-Id").filter(|id| !id.is_empty());
        let mut letter = Letter { to: given(to), cc: given(cc), subject, answers, ..Letter::default() };
        letter.settle(&self.settings);
        self.write(letter, true)
    }
    /// Let the user write a letter, and send it.
    pub fn write(&mut self, letter: Letter, is_shown: bool) -> Done {
        // From here on no signal ends the program before the letter is somewhere.
        let old = self.input.catch().map_err(|e| Fail::Tell(format!("mail: {}", bu_diag::file_error(&e))))?;
        let done = self.compose(letter, is_shown);
        self.input.release(old);
        self.has_failed |= done.is_err();
        done
    }
    /// Keep what the user wrote.
    fn bury(&self, letter: &Letter, is_whole: bool) -> Done {
        let path = letter::dead(&self.settings, &self.me);
        letter.bury(&self.settings, &self.me, is_whole).map_err(|e| trouble_at(&path, &e))
    }
    fn compose(&mut self, mut letter: Letter, is_shown: bool) -> Done {
        if letter.from.is_none() {
            letter.from = self.settings.get("from").filter(|from| !from.is_empty()).map(<[u8]>::to_vec);
        }
        if letter.reply_to.is_none() {
            letter.reply_to = self.settings.either("REPLYTO");
        }
        if is_shown {
            self.put(&[&letter.header(false)[..], b"\n"].concat())?;
        }
        let typed = if self.input.is_interactive { self.type_in(&mut letter) } else { self.read_in(&mut letter) };
        match typed {
            Ok(Escaped::Go | Escaped::Done) => (),
            Ok(Escaped::Dropped) => return Ok(()),
            // Whatever the reason, what was written so far is kept.
            Ok(Escaped::GivenUp) => return self.bury(&letter, false),
            Err(e) => {
                if let Err(Fail::Tell(line) | Fail::Say(line)) = self.bury(&letter, false) {
                    bu_sys::eprintln!("{line}");
                }
                return Err(e);
            }
        }
        if !letter.body.is_empty() && !letter.body.ends_with(b"\n") {
            letter.body.push(b'\n');
        }
        letter.settle(&self.settings);
        if letter.to.is_empty() && letter.cc.is_empty() && letter.bcc.is_empty() {
            self.bury(&letter, true)?;
            return Err("No recipients specified".into());
        }
        if letter.body.is_empty() && letter.files.is_empty() {
            if self.settings.has("skipempty") {
                return Ok(());
            }
            self.say(match &letter.subject {
                None => "No message, no subject; hope that's ok",
                Some(_) => "Null message body; hope that's ok",
            })?;
        }
        if let Err(e) = letter.send(&self.settings, &self.me) {
            if let Err(kept) = self.bury(&letter, true) {
                self.report(kept)?;
            }
            return Err(Fail::Tell(e));
        }
        Ok(())
    }
    /// Read a letter from a file or a program, where every line is text.
    fn read_in(&mut self, letter: &mut Letter) -> Result<Escaped, Fail> {
        let end = loop {
            match self.input.rest() {
                Ok(Typed::Interrupt) if self.settings.has("ignore") => (),
                end => break end,
            }
        };
        letter.body = self.input.taken();
        match end {
            Ok(Typed::End) => Ok(Escaped::Done),
            Ok(_) => Err(Fail::Tell("mail: interrupted, and the message is not sent".into())),
            Err(e) => Err(Fail::Tell(format!("mail: standard input: {}", bu_diag::file_error(&e)))),
        }
    }
    /// Ask for a field. The answer is no if the letter is given up.
    fn ask(&mut self, name: &str, value: &[u8], interrupts: &mut u32) -> Result<Option<Vec<u8>>, Fail> {
        loop {
            match self.input.field(name, value) {
                Ok(Typed::Line(line)) => return Ok(Some(line.trim_ascii().to_vec())),
                Ok(Typed::End) => return Ok(Some(value.to_vec())),
                Ok(Typed::Interrupt) if self.goes_on(interrupts)? => (),
                Ok(_) => return Ok(None),
                Err(e) => return Err(Fail::Tell(format!("mail: standard input: {}", bu_diag::file_error(&e)))),
            }
        }
    }
    /// The first interrupt is a question. With `ignore` none of them counts.
    fn goes_on(&mut self, interrupts: &mut u32) -> Result<bool, Fail> {
        if self.settings.has("ignore") {
            self.say("@")?;
            return Ok(true);
        }
        *interrupts += 1;
        if *interrupts > 1 {
            return Ok(false);
        }
        self.say("\n(Interrupt -- one more to kill letter)")?;
        Ok(true)
    }
    fn go_on(&mut self) -> Done {
        if self.input.is_terminal { self.say("(continue)") } else { Ok(()) }
    }
    /// Read a letter with its escapes from a user.
    fn type_in(&mut self, letter: &mut Letter) -> Result<Escaped, Fail> {
        let (mut interrupts, mut ends) = (0, 0);
        let is_terminal = self.input.is_terminal;
        if letter.subject.is_none() && is_terminal && (self.settings.has("ask") || self.settings.has("asksub")) {
            match self.ask("Subject: ", b"", &mut interrupts)? {
                Some(line) => letter.subject = Some(line).filter(|line| !line.is_empty()),
                None => return Ok(Escaped::GivenUp),
            }
        }
        let escape = match self.settings.get("escape") {
            None => Some(b'~'),
            Some(value) => value.first().copied(),
        };
        let ends_at_dot = self.settings.has("dot") || self.settings.has("ignoreeof");
        loop {
            let line = match self.input.line() {
                Ok(Typed::Line(line)) => line,
                Ok(Typed::End) if self.settings.has("ignoreeof") && is_terminal && ends < 25 => {
                    self.say("Use \".\" to terminate letter")?;
                    ends += 1;
                    continue;
                }
                Ok(Typed::End) => break,
                Ok(Typed::Interrupt) if self.goes_on(&mut interrupts)? => continue,
                Ok(Typed::Interrupt | Typed::Hangup) => return Ok(Escaped::GivenUp),
                Err(e) => return Err(Fail::Tell(format!("mail: standard input: {}", bu_diag::file_error(&e)))),
            };
            (interrupts, ends) = (0, 0);
            if line == b"." && ends_at_dot {
                break;
            }
            match (line.first(), escape) {
                (Some(first), Some(escape)) if *first == escape => match self.escaped_line(letter, &line, escape) {
                    Ok(Escaped::Go) => (),
                    Ok(Escaped::Done) => break,
                    Ok(end) => return Ok(end),
                    Err(e) => self.report(e)?,
                },
                _ => letter.body.extend([&line[..], b"\n"].concat()),
            }
        }
        for (setting, name, is_blind) in [("askcc", "Cc: ", false), ("askbcc", "Bcc: ", true)] {
            if !is_terminal || !self.settings.has(setting) {
                continue;
            }
            let list = if is_blind { &letter.bcc } else { &letter.cc };
            let before = letter::line(list);
            let Some(line) = self.ask(name, &before, &mut interrupts)? else { return Ok(Escaped::GivenUp) };
            if line != before {
                *(if is_blind { &mut letter.bcc } else { &mut letter.cc }) = typed(&line);
            }
        }
        Ok(Escaped::Done)
    }
    fn escaped_line(&mut self, letter: &mut Letter, line: &[u8], escape: u8) -> Result<Escaped, Fail> {
        let Some(&letter_of) = line.get(1) else { return Err("Unknown tilde escape.".into()) };
        let rest = line[2..].trim_ascii();
        let file_name = |session: &Self| match rest {
            b"" => Err(Fail::Say("Interpolate what file?".into())),
            _ => Ok(session.settings.file(&session.me, rest)),
        };
        match letter_of {
            c if c == escape => letter.body.extend([&line[1..], b"\n"].concat()),
            b'.' => return Ok(Escaped::Done),
            b'x' => return Ok(Escaped::Dropped),
            b'q' => {
                bu_sys::eprintln!("Interrupt");
                return Ok(Escaped::GivenUp);
            }
            b't' | b'c' | b'b' => {
                let list = match letter_of {
                    b't' => &mut letter.to,
                    b'c' => &mut letter.cc,
                    _ => &mut letter.bcc,
                };
                list.extend(typed(rest));
            }
            b's' => letter.subject = Some(rest.to_vec()),
            b'R' => letter.reply_to = Some(rest.to_vec()).filter(|address| !address.is_empty()),
            b'h' => {
                if !self.input.is_terminal {
                    return Err("The fields can only be asked for on a terminal.".into());
                }
                let mut interrupts = 0;
                let mut fields = Vec::new();
                let subject = letter.subject.clone().unwrap_or_default();
                for (name, value) in [
                    ("To: ", letter::line(&letter.to)),
                    ("Subject: ", subject),
                    ("Cc: ", letter::line(&letter.cc)),
                    ("Bcc: ", letter::line(&letter.bcc)),
                ] {
                    let Some(line) = self.ask(name, &value, &mut interrupts)? else { return Ok(Escaped::GivenUp) };
                    fields.push((line != value, line));
                }
                for ((is_changed, line), place) in fields.into_iter().zip(0..) {
                    match place {
                        _ if !is_changed => (),
                        0 => letter.to = typed(&line),
                        1 => letter.subject = Some(line).filter(|line| !line.is_empty()),
                        2 => letter.cc = typed(&line),
                        _ => letter.bcc = typed(&line),
                    }
                }
                self.go_on()?;
            }
            b'p' => {
                let files = letter.files.iter().map(|file| format!("Attached: {}\n", file.told()));
                let files = files.collect::<String>().into_bytes();
                let head = letter.header(false);
                let text = [b"-------\nMessage contains:\n", &head[..], &files, b"\n", &letter.body].concat();
                self.show(&text, false)?;
                self.go_on()?;
            }
            b'e' | b'v' => {
                match self.change(&letter.body, letter_of == b'v', &|_| Ok(())) {
                    Ok(Some(text)) => letter.body = text,
                    Ok(None) => (),
                    Err(e) => self.report(e)?,
                }
                self.go_on()?;
            }
            b'@' => {
                for name in words(rest)? {
                    let path = self.settings.file(&self.me, &name);
                    letter.files.push(Attachment::read(&path).map_err(|e| trouble_at(&path, &e))?);
                }
                for file in &letter.files {
                    self.say(&format!("Attached: {}", file.told()))?;
                }
            }
            b'd' => self.insert(letter, &letter::dead(&self.settings, &self.me))?,
            b'r' | b'<' if rest.starts_with(b"!") => {
                if self.is_only_told("run", &rest[1..]) {
                    return Ok(Escaped::Go);
                }
                let done = run::filter(&self.settings, &rest[1..], b"", Stdio::piped());
                self.input.is_interrupted();
                let (status, text) = done.map_err(|e| trouble(rest, &e))?;
                self.append(letter, &text);
                if !status.success() {
                    return Err(run::end(status).into());
                }
            }
            b'r' | b'<' => self.insert(letter, &file_name(self)?)?,
            b'w' => {
                if rest.is_empty() {
                    return Err(Fail::Tell("Write what file!?".into()));
                }
                let path = self.settings.file(&self.me, rest);
                if self.is_only_told("write", path.as_os_str().as_encoded_bytes()) {
                    return Ok(Escaped::Go);
                }
                let made = fs::OpenOptions::new().write(true).create_new(true).open(&path);
                let done = made.and_then(|mut file| file.write_all(&letter.body));
                done.map_err(|e| trouble_at(&path, &e))?;
                self.count(&path, &letter.body)?;
            }
            b'f' | b'F' | b'm' | b'M' => self.quote(letter, letter_of, rest)?,
            b'!' => self.escape(rest)?,
            b'|' => {
                if self.is_only_told("run", rest) {
                    return Ok(Escaped::Go);
                }
                let done = run::filter(&self.settings, rest, &letter.body, Stdio::piped());
                self.input.is_interrupted();
                let (status, text) = done.map_err(|e| trouble(rest, &e))?;
                if !status.success() {
                    return Err(run::end(status).into());
                }
                if text.is_empty() {
                    return Err(Fail::Tell(format!("No bytes from \"{}\" !?", shown(rest))));
                }
                letter.body.clear();
                self.append(letter, &text);
                self.go_on()?;
            }
            b':' | b'_' => {
                if self.command(rest, Source::Letter)? != Then::Go {
                    return Ok(Escaped::GivenUp);
                }
                self.go_on()?;
            }
            b'?' => self.put(ESCAPES.as_bytes())?,
            _ => return Err("Unknown tilde escape.".into()),
        }
        Ok(Escaped::Go)
    }
    fn append(&self, letter: &mut Letter, text: &[u8]) {
        letter.body.extend_from_slice(text);
        if !text.is_empty() && !text.ends_with(b"\n") {
            letter.body.push(b'\n');
        }
    }
    fn count(&mut self, path: &Path, text: &[u8]) -> Done {
        let name = shown(path.as_os_str().as_encoded_bytes());
        self.say(&format!("\"{name}\" {}/{}", text::lines(text).count(), text.len()))
    }
    fn insert(&mut self, letter: &mut Letter, path: &Path) -> Done {
        let text = fs::read(path).map_err(|e| trouble_at(path, &e))?;
        self.append(letter, &text);
        self.count(path, &text)
    }
    /// Put messages into the letter.
    fn quote(&mut self, letter: &mut Letter, how: u8, rest: &[u8]) -> Done {
        let list = match self.here()?.messages.is_empty() {
            true => return Err("No appropriate messages".into()),
            false => self.select(rest, Which::Present)?,
        };
        let numbers: Vec<_> = list.iter().map(|index| (index + 1).to_string()).collect();
        self.say(&format!("Interpolating: {}", numbers.join(" ")))?;
        let prefix = self.settings.get("indentprefix").unwrap_or(b"\t").to_vec();
        for index in list {
            self.mark(index, |message| (message.is_read, message.is_touched) = (true, true));
            let text = self.text_of(index, if matches!(how, b'F' | b'M') { How::Whole } else { How::Read })?;
            if matches!(how, b'f' | b'F') {
                self.append(letter, &text);
                continue;
            }
            for line in text::lines(&text) {
                // No line ends in blanks that nobody sees.
                let prefix = if line == b"\n" { prefix.trim_ascii_end() } else { &prefix };
                letter.body.extend([prefix, line].concat());
            }
            if !text.ends_with(b"\n") {
                letter.body.push(b'\n');
            }
        }
        self.go_on()
    }
}
/// How much of a message is shown.
#[derive(Clone, Copy, PartialEq, Eq)]
enum How {
    /// Without the fields that the user ignores.
    Read,
    Whole,
    /// As it came, with nothing decoded.
    Raw,
}
/// What an escape leaves to do, and how a letter ended.
enum Escaped {
    Go,
    Done,
    /// It is not sent, and kept.
    GivenUp,
    /// The user wants nothing of it.
    Dropped,
}
fn typed(line: &[u8]) -> Vec<Name> {
    addresses(line, true).iter().map(|name| Name::typed(name)).collect()
}
fn number(count: usize, what: &str) -> String {
    format!("{count} {what}{}", if count == 1 { "" } else { "s" })
}
/// What comes before the last word of a line.
fn before_last(line: &[u8]) -> &[u8] {
    let whole = words(line).map_or(0, |all| all.len());
    // The shortest start of the line that has all words but the last one.
    (0..line.len())
        .rev()
        .filter(|at| line[*at].is_ascii_whitespace())
        .map(|at| &line[..at])
        .find(|start| words(start).is_ok_and(|all| all.len() + 1 == whole))
        .unwrap_or_default()
}
/// The words of a command that needs one or more.
fn some(name: &str, rest: &[u8]) -> Result<Vec<Vec<u8>>, Fail> {
    let all = words(rest)?;
    if all.is_empty() {
        return Err(format!("{name} requires at least 1 arg(s)").into());
    }
    Ok(all)
}
/// The words of a command that takes no more than one.
fn one(name: &str, rest: &[u8]) -> Result<Vec<Vec<u8>>, Fail> {
    let all = words(rest)?;
    if all.len() > 1 {
        return Err(format!("{name} takes no more than 1 arg(s)").into());
    }
    Ok(all)
}

/// Whether this file is there, for the settings of the system and of the user.
pub fn read_settings(session: &mut Session, path: &OsStr) -> Result<bool, Fail> {
    match fs::metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        _ => session.source(Path::new(path), Source::Start).map(|_| true),
    }
}
