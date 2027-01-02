//! Shared less(1) and more(1) pager. Positions pair byte offsets with wrapped rows.
//! Keys, options and prompts follow the manuals and the adjacent captures.
#![forbid(unsafe_code)]
mod charset;
mod command;
mod display;
mod files;
mod filter;
mod glyph;
mod history;
mod input;
mod keyfiles;
mod keys;
mod layout;
mod line;
mod links;
mod more;
mod mouse;
mod names;
mod options;
mod plain;
mod prompt;
mod search;
mod secure;
mod settings;
mod shell;
mod style;

use bu_screen::{Decoder, Event, Input, Key};
use bu_sys::signal::{SIGHUP, SIGINT};
use display::{Bottom, Display};
use glyph::Ruler;
use history::{History, Mark};
use input::{InputFile, Source};
use keys::Ahead;
use layout::{Layout, Page, Position};
use line::{Edited, Line};
use links::{Opener, Selected};
use options::{Amount, Options};
use prompt::PromptInfo;
use search::{Hunt, Search};
use secure::Feature;
use settings::{Dialog, Named, Step};
use std::collections::BTreeMap;
use std::{
    borrow::Cow,
    ffi::{OsStr, OsString},
    io::{self, Write},
    os::{
        fd::AsFd,
        unix::ffi::{OsStrExt, OsStringExt},
    },
    process::ExitCode,
    time::Duration,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Less,
    More,
}
impl Mode {
    fn name(self) -> &'static str {
        match self {
            Self::Less => "less",
            Self::More => "more",
        }
    }
}

enum Action {
    Quit,
    Next,
    File(usize),
    /// Take this file off the list.
    Remove,
    Signal(i32),
    Status(u8),
    /// A file on the list that is open already.
    Examine(usize, InputFile),
    Tag(Vec<files::Address>),
    Found(usize, usize, Search),
}

#[derive(Default)]
struct Visit {
    later: bool,
    /// The file that was shown last.
    here: Option<OsString>,
    found: Option<(usize, Search)>,
    /// The last search, which goes along to the next file.
    search: Option<Search>,
    /// Something stands on the terminal that the first screen would hide.
    printed: bool,
    /// Why another file did not open, for the file that comes back.
    message: Option<Vec<u8>>,
    /// Which way to go on from there: forward or back.
    onward: Option<bool>,
    at: Position,
    /// It is a mark, which belongs at the bottom of the screen or at the top.
    marked: Option<bool>,
    places: BTreeMap<OsString, Position>,
    /// The file and the line of each mark, and whether that line belongs at
    /// the bottom of the screen.
    marks: BTreeMap<u8, (OsString, usize, bool)>,
    history: History,
    /// The last pattern of the history is one of a filter.
    filtered: bool,
    /// The lines of the other questions, which only this session keeps.
    typed: Vec<Vec<u8>>,
    /// The last command of `!`.
    shell: command::Command,
    /// The link that ^O^N or ^O^P found, and its file.
    link: Option<(OsString, Selected)>,
}
impl Visit {
    fn link_in(&self, name: &OsStr) -> Option<&Selected> {
        let link = self.link.as_ref().filter(|link| link.0 == name);
        link.map(|link| &link.1)
    }

    fn marks_in(&self, name: &OsStr) -> BTreeMap<u8, (usize, bool)> {
        let marks = self.marks.iter().filter(|(_, mark)| mark.0 == name);
        marks.map(|(&id, mark)| (id, (mark.1, mark.2))).collect()
    }

    /// Take over the marks of earlier sessions. A file that is on the list has
    /// the name that it has there.
    fn read_marks(&mut self, files: &[OsString]) {
        let listed: BTreeMap<_, _> = files
            .iter()
            .filter_map(|file| Some((std::path::absolute(file).ok()?.into_os_string(), file)))
            .collect();
        for mark in &self.history.marks {
            let file = names::os(mark.file.clone());
            let file = listed
                .get(&file)
                .map_or(file.clone(), |file| (*file).clone());
            self.marks
                .insert(mark.letter, (file, mark.byte, mark.line > 1));
        }
    }

    /// The last pattern of the history, which can come from an earlier less or
    /// from a filter. It counts as the last search where there was none, also
    /// when it is not valid.
    fn last_search(&self, opt: &Options) -> Result<Option<Search>, ()> {
        let Some(pattern) = self.history.search.last() else {
            return Ok(None);
        };
        let search = Search::new(pattern, false, opt, &[search::LITERAL]);
        let mut search = search.map_err(drop)?;
        search.of_filter = self.filtered;
        Ok(Some(search))
    }

    /// Save the history, and the marks of files that have a name.
    fn save(&self, opt: &Options, name: Option<&OsStr>, rows: usize) {
        let here = name.map(|name| (b'\'', (name.to_owned(), self.at.byte, false)));
        let marks = self.marks.iter().map(|(&id, mark)| (id, mark.clone()));
        let marks = marks.filter(|(id, _)| id.is_ascii_alphabetic());
        let (lower, upper): (Vec<_>, Vec<_>) = marks.partition(|(id, _)| id.is_ascii_lowercase());
        let marks = lower.into_iter().chain(upper).chain(here);
        let marks = marks.filter(|(_, (file, ..))| file != "-");
        let marks = marks.filter_map(|(letter, (file, byte, bottom))| {
            Some(Mark {
                letter,
                line: if bottom {
                    rows.saturating_sub(1) as isize
                } else {
                    1
                },
                byte,
                file: std::path::absolute(file).ok()?.into_os_string().into_vec(),
            })
        });
        self.history.save(opt, &marks.collect::<Vec<_>>());
    }
}

fn open_trouble(name: &OsStr, error: &io::Error) -> Vec<u8> {
    let inner = error.get_ref().and_then(|e| e.downcast_ref());
    if let Some(input::Replacement(name, error)) = inner {
        return open_trouble(name, error);
    }
    let mut msg = name.as_bytes().to_vec();
    if error.kind() == io::ErrorKind::IsADirectory {
        msg.extend_from_slice(b" is a directory");
    } else if error.get_ref().is_some_and(|e| e.is::<input::Irregular>()) {
        msg.extend_from_slice(b" is not a regular file (use -f to see it)");
    } else {
        msg.extend_from_slice(b": ");
        msg.extend_from_slice(bu_diag::file_error(error).as_bytes());
    }
    msg
}

/// What came of opening a file.
enum Opened {
    File(InputFile),
    Trouble(io::Error),
    /// The key or the signal of someone who did not wait for its preprocessor.
    Left(Input),
}
/// Wait until it is known what stands for a file. A q ends the wait. Other keys, and
/// what follows them, are for the text. An interrupt is for the preprocessor.
fn opened(
    file: io::Result<InputFile>,
    opt: &Options,
    display: &mut Display,
    decoder: &mut Decoder,
) -> io::Result<Opened> {
    let mut file = match file {
        Ok(file) => file,
        Err(e) => return Ok(Opened::Trouble(e)),
    };
    let mut typed = decoder.is_waiting();
    loop {
        match file.settled(Duration::from_millis(20)) {
            Ok(true) => return Ok(Opened::File(file)),
            Ok(false) => (),
            Err(e) => return Ok(Opened::Trouble(e)),
        }
        let left = match display.tty.wait(Duration::ZERO)? {
            Event::Key(key @ (b'q' | b'Q')) if !typed => Input::Key(Key::Byte(key)),
            Event::Key(key) => {
                decoder.push(&[key]);
                typed = true;
                continue;
            }
            Event::Signal(SIGINT) if !opt.quit_intr => {
                display.enter()?;
                continue;
            }
            Event::Signal(sig) => Input::Signal(sig),
            Event::Eof => Input::Eof,
            Event::Suspend if opt.closed.has(Feature::Stop) => {
                display.enter()?;
                continue;
            }
            Event::Suspend => {
                display.suspend()?;
                continue;
            }
            Event::Resize | Event::Timeout => continue,
        };
        return Ok(Opened::Left(left));
    }
}

/// Wait until a pipe has sent more or has ended, or until a signal or a q ends the wait, which is
/// what is left then. Every wait for a pipe is here, and there is one rule for all: a command waits
/// until the text that it needs is there, the keys that come meanwhile stay in line in `ahead`,
/// and an interrupt drops them.
fn arrives(
    src: &mut Source,
    opt: &Options,
    display: &mut Display,
    ahead: &mut Ahead,
) -> io::Result<Option<Input>> {
    // F goes on behind the end, and in a file.
    let running = src.pipe && !src.eof;
    let turn = Duration::from_millis(if running { 0 } else { 100 });
    loop {
        let input = match display.tty.wait(turn)? {
            Event::Key(key) if keys::byte(opt.intr) == Key::Byte(key) => Input::Signal(SIGINT),
            Event::Key(key) => match ahead.push(key) {
                true => Input::Key(Key::Byte(key)),
                false => continue,
            },
            Event::Signal(sig) => Input::Signal(sig),
            Event::Eof => Input::Eof,
            Event::Resize => Input::Resize,
            Event::Suspend => Input::Suspend,
            Event::Timeout => {
                src.fresh |= src.update()?;
                if src.fresh || !running {
                    return Ok(None);
                }
                src.pause(Duration::from_millis(50))?;
                continue;
            }
        };
        return Ok(Some(input));
    }
}
/// Wait until a command has the text that it needs, or until the pipe ends. After a signal, which
/// is what is left, the command makes do with the text that is there.
fn wait_for(
    src: &mut Source,
    opt: &Options,
    display: &mut Display,
    ahead: &mut Ahead,
    mut enough: impl FnMut(&mut Source, &Display) -> io::Result<bool>,
) -> io::Result<Option<Input>> {
    let mut stop = None;
    let mut told = !display.drawn;
    while stop.is_none() && !src.eof && !enough(src, display)? {
        if !std::mem::replace(&mut told, true) {
            let mut text = prompt::waiting(opt);
            text.truncate(display.size().1);
            display.say(&text)?;
        }
        stop = arrives(src, opt, display, ahead)?;
    }
    if stop.is_some() {
        ahead.clear()
    }
    Ok(stop)
}

fn tag_trouble(error: &io::Error) -> &'static str {
    if error.kind() == io::ErrorKind::Other {
        "No such tag in tags file"
    } else {
        "No tags file"
    }
}

/// A message for standard error or output. A name in it must not send the terminal commands.
fn told(text: &[u8], out: impl AsFd) -> Cow<'_, [u8]> {
    if bu_sys::isatty(out.as_fd()) {
        layout::printable(text).into()
    } else {
        text.into()
    }
}

/// Report a file that cannot be opened and move on. Writing to a pipe or a
/// file, less reports on stdout in sequence with the text, as the reference
/// does (suite cases `missing` and `directory`). more names itself on stderr.
fn report_open(mode: Mode, interactive: bool, name: &OsStr, error: &io::Error) -> io::Result<()> {
    let more = mode == Mode::More;
    if more && error.kind() == io::ErrorKind::IsADirectory {
        let mut out = bu_sys::stdout();
        out.write_all(b"\n*** ")?;
        out.write_all(&told(name.as_bytes(), io::stdout()))?;
        out.write_all(b": directory ***\n\n")?;
        return out.flush();
    }
    let mut msg = Vec::new();
    if more {
        // util-linux more names itself, and a pipe's reader sees status 0.
        msg.extend_from_slice(mode.name().as_bytes());
        msg.extend_from_slice(b": cannot open ");
    }
    msg.extend(open_trouble(name, error));
    if more || interactive {
        let mut err = bu_sys::messages().lock();
        err.write_all(&told(&msg, io::stderr()))?;
        err.write_all(b"\n")
    } else {
        msg.push(b'\n');
        let mut out = bu_sys::stdout();
        out.write_all(&msg)?;
        out.flush()
    }
}

const RETURN: &[u8] = b"  (press RETURN)";
fn say(text: impl AsRef<[u8]>) -> Option<Vec<u8>> {
    Some([text.as_ref(), RETURN].concat())
}

/// A command that needs another key.
enum Wait {
    Colon,
    Escape,
    Zed,
    /// `m`, `M`, or `'`, and `u` for ESC-m, which removes a mark.
    Mark(u8),
    CtrlX,
    /// ^O and the keys after it are about links.
    Link,
    Option(Dialog),
    /// `|`, and the mark that it goes to.
    Pipe,
    /// ESC-^F or ESC-^B, and the first of the two brackets.
    Brackets(bool, Option<u8>),
    /// What a mouse did, with nothing to wait for.
    Mouse(mouse::Event),
}
impl Wait {
    fn label(&self) -> Option<Vec<u8>> {
        Some(match self {
            Self::Colon => b" :".to_vec(),
            Self::Zed => b" Z".to_vec(),
            Self::Mark(b'm' | b'M') => b"set mark: ".to_vec(),
            Self::Mark(b'\'') => b"goto mark: ".to_vec(),
            Self::Mark(_) => b"clear mark: ".to_vec(),
            Self::Option(dialog) => dialog.label(),
            Self::Pipe => b"|mark: ".to_vec(),
            Self::Brackets(_, None) => b"Brackets: ".to_vec(),
            Self::Brackets(_, Some(open)) => [b"Brackets: ".as_slice(), &[*open]].concat(),
            Self::CtrlX => b" ^X".to_vec(),
            Self::Link => b" ^O".to_vec(),
            Self::Escape => b" ESC".to_vec(),
            Self::Mouse(_) => return None,
        })
    }
}

/// A line that someone types at the bottom of the screen.
#[derive(Clone, Copy)]
enum Ask {
    /// `/` or `?`
    Search(u8),
    /// `&`
    Filter,
    Examine,
    Tag,
    Value(Named, &'static str),
    /// `!` or `#`
    Shell(u8),
    /// The command that `|` sends the text from one place to another.
    Pipe(usize, usize),
    /// `+`
    First,
    /// -o, -O, or `s`, and whether it writes over a file.
    Log(bool),
}
impl Ask {
    fn label(self, flags: &[u8]) -> Vec<u8> {
        match self {
            Self::Search(b'/') => search::edit_label("/", flags),
            Self::Search(_) => search::edit_label("?", flags),
            Self::Filter => search::edit_label("&/", flags),
            Self::Examine => b"Examine: ".to_vec(),
            Self::Tag => b"tag: ".to_vec(),
            Self::Value(_, ask) => ask.into(),
            Self::Shell(mark) => vec![mark],
            Self::Pipe(..) => b"!".to_vec(),
            Self::First => b"+".to_vec(),
            Self::Log(false) => b"log file: ".to_vec(),
            Self::Log(true) => b"Log file: ".to_vec(),
        }
    }
    /// The switch that a key turns on before the first letter of a pattern.
    fn switch(self, key: &Key, flags: &[u8]) -> Option<u8> {
        let Key::Byte(key) = *key else { return None };
        let flag = search::switch(key).filter(|_| !flags.contains(&search::LITERAL))?;
        match self {
            Self::Search(_) => Some(flag),
            Self::Filter => Some(flag).filter(|_| matches!(key, b'!' | 14 | 18)),
            _ => None,
        }
    }
    /// The earlier lines that belong to the question.
    fn past(self, visit: &Visit) -> &[Vec<u8>] {
        match self {
            Self::Search(_) | Self::Filter => &visit.history.search,
            Self::Shell(_) | Self::Pipe(..) => &visit.history.shell,
            Self::Examine => &visit.typed,
            _ => &[],
        }
    }
    fn is_command(self) -> bool {
        matches!(self, Self::Shell(_) | Self::Pipe(..))
    }
    fn takes_names(self) -> bool {
        self.is_command() || matches!(self, Self::Examine | Self::Log(_))
    }
}
/// What stands in the last row while a line is typed.
fn draw_line(display: &mut Display, ask: Ask, flags: &[u8], line: &Line) -> io::Result<()> {
    let before = [&ask.label(flags), line.before_cursor()].concat();
    display.prompt(&before, line.after_cursor())
}

/// `n` and what stands before it: how often, in which direction, and whether
/// to go on in the other files.
#[derive(Clone, Copy)]
struct Repeat {
    count: usize,
    reverse: bool,
    across: bool,
}
fn page_file(
    opt: &mut Options,
    index: usize,
    src: &mut Source,
    visit: &mut Visit,
    tag: Option<&files::Address>,
    display: &mut Display,
    decoder: &mut Decoder,
) -> io::Result<Action> {
    let mut input = None;
    // What stands on the terminal goes away with the first screen.
    if std::mem::take(&mut visit.printed) {
        let mut err = bu_sys::messages().lock();
        err.write_all(b"Press RETURN to continue ")?;
        let key = decoder.read(&mut display.tty, Duration::MAX)?;
        err.write_all(b"\n")?;
        if key != Input::Key(Key::Enter) {
            input = Some(key)
        }
    }
    let name = opt.files[index].clone();
    visit.at = Position::default();
    if visit.later && !opt.all_files && tag.is_none() {
        visit.at = visit.places.get(&name).copied().unwrap_or_default();
    }
    let mut search = visit.search.take();
    let action = view(
        opt,
        index,
        src,
        visit,
        tag,
        display,
        decoder,
        input,
        false,
        &mut search,
    )?;
    visit.places.insert(name, visit.at);
    if let Some(search) = &mut search {
        search.hit = None
    }
    visit.search = search;
    Ok(action)
}

/// Show one file, or the help, until a command leaves it.
#[allow(clippy::too_many_arguments)]
fn view(
    opt: &mut Options,
    index: usize,
    src: &mut Source,
    visit: &mut Visit,
    tag: Option<&files::Address>,
    display: &mut Display,
    decoder: &mut Decoder,
    mut pending_input: Option<Input>,
    help: bool,
    search: &mut Option<Search>,
) -> io::Result<Action> {
    let mut editor = Line::default();
    // ^S asks which part of the pattern the next digit names.
    let mut part = false;
    // ^P after `!`: say nothing when the command is done.
    let mut quiet = false;
    let mut editing: Option<Ask> = None;
    let mut waiting: Option<Wait> = None;
    let mut first = true;
    let startup = !help && (!visit.later || opt.all_files);
    let mut following = startup && opt.follow;
    // ESC-F: where a search starts in what arrives.
    let mut until: Option<Hunt> = None;
    let mut shift = 0usize;
    let mut top = visit.at;
    // Where '' goes back to.
    let mut last: Option<Position> = None;
    let mut skip = if startup { opt.start } else { 0 };
    let mut initial_pattern = startup && opt.pattern.is_some();
    let mut message = visit.message.take();
    // What to say when Return takes the message away.
    let mut behind = None;
    // A search or a line number that fails at the start shows no text.
    let mut nothing = false;
    // The end of the text comes to the last row: the end of all of it, or of what is there.
    let mut waiting_end = startup && opt.end && !following;
    let mut to_end = following;
    // How many lines are still to go down.
    let mut advance = 0;
    // The page that an interrupt left as it is, with less text than it has room for.
    let mut given_up = None;
    // What to say of a command whose wait was ended.
    let mut unmet = None;
    // A key that came before the text is for the first screen.
    let mut typed_before = pending_input.is_some();
    let mut changed = true;
    let mut number = Vec::new();
    let mut half = 0;
    let mut ahead = Ahead::new(decoder, if startup { &opt.initial } else { b"" });
    let mut header_start = 0;
    let mut body = 0;
    let mut tabs = opt.tabs.clone();
    let mut unread = None;
    let here = opt.files[index].clone();
    let mut marks = visit.marks_in(&here);
    let mut modifiers = Vec::new();
    let mut filename = true;
    let mut partial = true;
    let mut setup = false;
    let mut initial_target = None;
    let mut bottom_align = false;
    // Whether a key or an interrupt came since the first screen.
    let mut touched = false;
    // The row of the line that the mouse marked, if it was the last to set that mark.
    let mut clicked = None;
    let mut filtered = !opt.filters.is_empty();
    // The place of the first row when a filter was typed.
    let mut covered = None;
    // What an option became is told under the screen as it was before.
    let mut painted = Vec::new();
    // What each row of the screen has, as it was drawn last.
    let mut drawn: Vec<Option<layout::Place>> = Vec::new();
    let mut still = false;
    // Whether the painted rows stand at the bottom.
    let mut lowered = false;
    // The width of the screen, and the byte where a top row inside a line starts.
    let mut folded = None;
    // The file that takes the place of the one that is followed.
    let mut next: Option<InputFile> = None;
    loop {
        visit.at = top;
        if !first && !help {
            // -F is about the first screen, and turns itself off after it.
            opt.quit = false
        }
        if std::mem::take(&mut waiting_end) {
            pending_input = wait_for(src, opt, display, &mut ahead, |_, _| Ok(false))?;
            to_end = true;
            changed = true;
        }
        let name = &opt.files[index];
        let (rows, width) = display.size();
        let full = rows.saturating_sub(1).max(1);
        let header_rows = opt.header.min(full.saturating_sub(1));
        let height = full - header_rows;
        let step = opt.step(rows.saturating_sub(header_rows), height);
        if !following {
            // It was awaited for the sake of following alone.
            next = None;
        }
        if following && opt.follow_name && next.is_none() && src.rotated(name) {
            next = Some(InputFile::open(name, opt)?);
        }
        let ready = match &mut next {
            Some(input) => input.settled(Duration::ZERO)?,
            None => false,
        };
        let replacement = next.take_if(|_| ready);
        let rotated = replacement.is_some();
        if let Some(input) = replacement {
            *src = Source::new(input, opt)?;
            // A new descriptor already has its current size. An equal-length
            // rotation needs a redraw even when update sees no growth.
            changed = true;
            setup = false;
            to_end = true;
            top = Position::default();
        }
        let len = src.len;
        let arrived = if src.pipe || following {
            // What a wait has read is shown before more is read, so that the first screen never
            // knows the end of a pipe that has more text than it.
            std::mem::take(&mut src.fresh) || src.update()? || rotated
        } else {
            false
        };
        if rotated || src.len < len {
            // All of it is new.
            until = until.map(|_| Hunt::new(0, 1));
        }
        // Data beyond a full page leaves the page and its prompt as they are.
        if arrived && (following || partial || advance > 0) {
            changed = true
        }
        if following && opt.close && src.pipe && src.eof {
            following = false;
            to_end = true;
            changed = true
        }
        if !setup && (src.len != 0 || src.eof) {
            if top.byte >= src.len {
                top = Position::default()
            }
            if opt.header != 0 {
                header_start = src.line(0, opt.header_start)?;
                body = src.line(header_start, opt.header.min(full.saturating_sub(1)))?;
                if top.byte < body {
                    top = Position::at(body);
                }
            }
            let mut at = 0;
            for _ in 0..opt.modelines {
                if at >= src.len {
                    break;
                }
                let end = src.next(at, false)?;
                if let Some(stops) = files::modeline(&src.text(at, end)?) {
                    tabs = stops;
                    break;
                }
                at = end;
            }
            if let Some(address) = tag {
                initial_target = Some(address.locate(src)?)
            }
            if let Some((pos, q)) = visit.found.take() {
                initial_target = Some(pos);
                *search = Some(q)
            }
            setup = true;
        }
        if first && (src.len != 0 || src.eof) {
            if skip > 0 {
                let mut line = |src: &mut Source, _: &Display| {
                    while skip > 0 && top.byte < src.len {
                        let end = src.next(top.byte, false)?;
                        // The end of the text counts as a line.
                        if end == src.len && (skip > 1 || !src.eof) {
                            break;
                        }
                        top = Position::at(end);
                        skip -= 1;
                    }
                    Ok(skip == 0)
                };
                pending_input = wait_for(src, opt, display, &mut ahead, &mut line)?;
                if line(src, display)? {
                    initial_target = Some(top.byte)
                } else {
                    let why = say(format!("Cannot seek to line number {}", opt.start + 1));
                    match pending_input {
                        Some(_) => unmet = why,
                        None => message = why,
                    }
                    nothing = true;
                    skip = 0;
                    top = Position::at(body);
                }
            }
            let pattern = opt.pattern.as_deref();
            let wanted = std::mem::take(&mut initial_pattern) && pending_input.is_none();
            if let Some(pattern) = pattern.filter(|_| wanted) {
                if let Ok(mut query) = Search::new(pattern, false, opt, &opt.modifiers) {
                    // +N can lead further down first.
                    let hunt = &mut Hunt::new(top.byte, 1);
                    let stop = &mut pending_input;
                    query.hit = query.look(src, hunt, false, display, &mut ahead, opt, stop)?;
                    if query.hit.is_some() {
                        initial_target = query.hit.filter(|_| !query.keep);
                    } else if stop.is_none() {
                        message = say("Pattern not found");
                        nothing = true;
                    }
                    visit.history.add_search(pattern, opt);
                    *search = Some(query)
                } else {
                    message = say("Invalid pattern");
                    nothing = true;
                }
            }
        }
        if let (Some(pos), Some(query)) = (initial_target, search.as_ref()) {
            shift = query.visible_shift(src, pos, Ruler { opt, tabs: &tabs }, width, shift)?;
        }
        if opt.file_size && src.eof {
            src.count_lines()?
        }
        let layout = Layout {
            opt,
            width,
            height,
            shift,
            tabs: &tabs,
            header_start,
            header_rows,
            body,
            unread,
            underline: None,
            marks: &marks,
            highlight: search.as_ref().filter(|q| !q.hidden),
            link: visit
                .link_in(&here)
                .map(|link| (link.line, link.text.start, link.text.end)),
        };
        if let Some((columns, place, byte)) = folded.take() {
            // Another width, and the text at the top is in another row.
            if columns != width && place == top {
                top = layout.locate(src, byte)?
            }
        }
        if std::mem::take(&mut filtered) {
            let below = covered.is_some();
            top = covered.take().unwrap_or(top);
            // The first line goes on to the next one that is not hidden.
            if top.lead > 0 {
                // The start of the text is on the screen.
                top.byte = body
            }
            let shown = layout.visible(src, Position { row: 0, ..top })?;
            if shown.byte != top.byte {
                top = shown
            }
            if below {
                top = layout.uncovered(src, top)?
            }
        }
        if let Some(at) = initial_target.take() {
            top = layout.place(src, at)?
        }
        if let Some(low) = visit.marked.take_if(|_| setup) {
            top = layout.locate(src, top.byte)?;
            top = if low {
                let end = layout.page(src, top, 1)?.next;
                layout.back(src, end, height)?
            } else {
                layout.uncovered(src, top)?
            }
        }
        if std::mem::take(&mut to_end) || following && arrived {
            top = layout.bottom(src)?;
        }
        if let (Some(hunt), Some(query), true) = (&mut until, &*search, arrived) {
            if let Some(at) = query.find(src, hunt, query.backwards, false, display, opt)? {
                // The line that matches comes to the last row.
                let end = src.next(at, false)?;
                top = layout.back(src, Position::at(end), height)?;
                until = None;
                following = false;
                changed = true;
                display.bell(opt, false)?;
            }
        }
        if advance > 0 {
            let below = layout.page(src, top, height)?.next;
            // No further than the last line in the last row. The rest is for what comes later.
            let more = layout.page(src, below, advance)?.rows.len();
            if more > 0 {
                top = layout.page(src, top, more)?.next;
                changed = true;
            }
            advance -= more.min(advance);
            if src.eof {
                advance = 0;
                changed = true;
            }
        }
        if top.row > 0 {
            folded = Some((width, top, layout.start(src, top)?))
        }
        let mut page = layout.frame(src, top)?;
        // The page has room for more text. With -F, less must also know whether there is more.
        let ends = page.next.byte >= src.len;
        let short = page.rows.len() < full || ends && (opt.quit && first || !src.finished()?);
        let short = short && !src.eof && given_up != Some(top);
        let unknown = opt.file_size && !src.eof && given_up != Some(top);
        let pending = unknown || short && (src.len == 0 || opt.quit && first);
        // The commands behind + come before the first screen, once there is any text.
        let commands = startup && first && !opt.initial.is_empty();
        let below = following || advance > 0;
        let early = ahead.commands() && src.len > 0 && !below;
        let wait = below || (short || unknown) && !early;
        if !pending && changed && !early && (typed_before || pending_input.is_none()) {
            // A key typed before the first screen comes first.
            let quick = first && pending_input.is_none() && message.is_none();
            if quick && opt.quit && page.end && !help && !following && opt.files.len() == 1 {
                let mut out = bu_sys::stdout();
                for row in &page.rows {
                    out.write_all(row)?;
                    out.write_all(b"\r\n")?;
                }
                out.flush()?;
                return Ok(Action::Next);
            }
            if first && !touched {
                // The first short input scrolls up from the bottom. A jump,
                // a header or a subsequent file paints from row one.
                bottom_align = startup
                    && !visit.later
                    && page.end
                    && top.byte == 0
                    && search.is_none()
                    && opt.header == 0
                    && opt.columns == 0
                    && !opt.clear;
            } else if touched && message.is_some() {
                // Measured: what has a message to show draws from row one from then on.
                bottom_align = false;
            }
            let info = PromptInfo {
                opt,
                page: &page,
                index,
                first: filename,
                shift,
                height: full,
                uri: None,
            };
            let mut label = if part {
                PART.to_vec()
            } else if let Some(ask) = editing {
                [&ask.label(&modifiers), editor.before_cursor()].concat()
            } else if let Some(label) = waiting.as_ref().and_then(Wait::label) {
                label
            } else if let Some(msg) = &message {
                msg.clone()
            } else if !number.is_empty() {
                [b":", number.as_slice()].concat()
            } else if help {
                info.label(src, b'h')?
            } else if wait {
                info.label(src, b'w')?
            } else {
                info.label(src, opt.style)?
            };
            if label.is_empty() {
                label.push(b':')
            }
            let edit = editing.is_some() || waiting.is_some() || !number.is_empty();
            if !(edit || message.is_some() || following || opt.filters.is_empty()) {
                label.splice(0..0, display::FILTERED.iter().copied());
            }
            // Until the page fills or the input ends, the next paint is still
            // the first one.
            partial = !src.eof && page.next.byte >= src.len;
            if !following && !partial && message.is_none() && !edit {
                filename = false
            }
            if std::mem::take(&mut nothing) || commands && (edit || message.is_some()) {
                filename = true;
                if display.drawn {
                    // The file from before stays on the screen.
                    display.notice(opt, &label)?;
                    drawn.clear();
                    first = false;
                    changed = false;
                    continue;
                }
                page.rows = vec![Vec::new(); full];
                page.places.clear();
                still = false;
            }
            page.short = bottom_align && page.rows.len() < full && display.inline();
            if bottom_align && page.rows.len() < full && !page.short {
                page.lower(full);
                page.rows.splice(
                    0..0,
                    std::iter::repeat_n(Vec::new(), full - page.rows.len()),
                );
            }
            if (edit || message.is_some()) && display.raised > 0 && (still || page.rows == painted)
            {
                // Measured: what stands on the screen stays, with the rows of a long message that
                // moved the text up.
                match edit {
                    true => {
                        display.prompt(&label, if part { b"" } else { editor.after_cursor() })?
                    }
                    false => display.tell(opt, &label)?,
                }
                changed = false;
                continue;
            }
            still &= edit || message.is_some() && lowered == bottom_align;
            if still {
                page.rows.clone_from(&painted)
            } else {
                painted.clone_from(&page.rows);
                lowered = bottom_align;
                drawn.clone_from(&page.places);
                if page.short {
                    // Only the terminal knows which rows these are.
                    drawn.clear()
                }
            }
            let bottom = if edit {
                let after = if part { b"" } else { editor.after_cursor() };
                Bottom::Typed(&label, after)
            } else if message.is_some() || wait {
                Bottom::Message(&label)
            } else {
                Bottom::Prompt(&label)
            };
            display.show(opt, &page, bottom)?;
            // The last screen is there for a moment, and stays under -X.
            if !help && !following && page.end && opt.quit_eof && message.is_none() {
                return Ok(Action::Next);
            }
            first = partial;
            changed = false;
        }
        // Local latency budget matches bu-screen's signal poll bound.
        let timeout = if arrived && !src.eof {
            Duration::ZERO
        } else if !src.eof {
            Duration::from_millis(100)
        } else {
            Duration::MAX
        };
        ahead.pending.go_to((editing.is_some(), waiting.is_some()));
        typed_before = false;
        let (input, mapped) = if let Some(input) = pending_input.take() {
            (input, false)
        } else if wait {
            let stop = arrives(src, opt, display, &mut ahead)?;
            (stop.unwrap_or(Input::Timeout), false)
        } else {
            ahead.read(&mut display.tty, timeout)?
        };
        // The file can be truncated while we wait for a command. Refresh
        // both ends of the displayed page before using its offsets again.
        if !src.pipe && !following && src.update()? {
            if top.byte >= src.len {
                top = layout.back(src, Position::at(src.len), layout.height)?;
            }
            page = layout.frame(src, top)?;
            changed = true;
        }
        let layout = Layout {
            highlight: None,
            link: None,
            ..layout
        };
        let mut said = unmet.take();
        if display.drawn && !touched && !matches!(input, Input::Timeout | Input::Eof) {
            touched = true;
        }
        let key = match input {
            Input::Key(key) => key,
            Input::Eof => return Ok(Action::Quit),
            Input::Signal(SIGINT) if opt.quit_intr => return Ok(Action::Status(2)),
            Input::Signal(SIGINT) => {
                if following {
                    // Measured: a short file stays at the bottom, and a pipe does not.
                    if bottom_align || !src.pipe {
                        top = layout.bottom(src)?
                    } else {
                        top.lead = 0
                    }
                    to_end = !opt.filters.is_empty();
                }
                bottom_align = false;
                ahead.clear();
                advance = 0;
                // What the first screen waits for did not come, so the start of the text is there.
                if std::mem::take(&mut skip) > 0 {
                    said = say(format!("Cannot seek to line number {}", opt.start + 1));
                    nothing = true;
                }
                initial_pattern = false;
                // An interrupt also ends the filters, which can be what is slow.
                if !opt.filters.is_empty() {
                    opt.filters.clear();
                    opt.filters_changed += 1;
                }
                following = false;
                editing = None;
                waiting = None;
                message = said;
                part = false;
                until = None;
                number.clear();
                editor.take();
                given_up = Some(top);
                // The terminal drops what it had not shown yet when it sends the signal.
                display.repaint();
                display.resume()?;
                display.bell(opt, false)?;
                changed = true;
                continue;
            }
            Input::Signal(sig) => return Ok(Action::Signal(sig)),
            Input::Timeout => continue,
            Input::Suspend if opt.closed.has(Feature::Stop) => {
                display.enter()?;
                message = said.or(message);
                changed = true;
                continue;
            }
            Input::Suspend => {
                display.suspend()?;
                bottom_align = false;
                message = said.or(message);
                changed = true;
                continue;
            }
            Input::Resize => {
                bottom_align = false;
                top.lead = 0;
                // The end stays on the screen.
                to_end |= following;
                // Measured: a message is gone with the old size, and so is what is typed.
                message = said;
                editing = None;
                waiting = None;
                editor.take();
                number.clear();
                if opt.header > 0 {
                    body = src.line(
                        header_start,
                        opt.header.min(display.size().0.saturating_sub(2)),
                    )?;
                    if top.byte < body {
                        top = Position::at(body)
                    }
                }
                changed = true;
                continue;
            }
        };

        // Only a key that leaves less ends F.
        following = false;
        let idle = editing.is_none() && waiting.is_none();
        let event = match &key {
            Key::Unknown(bytes) if idle => mouse::report(bytes),
            _ => None,
        };
        let key = if let Some(event) = event.filter(|e| opt.mouse != 0 || e.is_wheel()) {
            waiting = Some(Wait::Mouse(event));
            key
        } else if mapped {
            key
        } else {
            // A digit that goes on with a number is no command.
            let digit = matches!(key, Key::Byte(b'0'..=b'9'));
            if digit && !number.is_empty() && editing.is_none() && waiting.is_none() {
                key
            } else {
                let edit = editing.is_some();
                let Some(k) = opt.keys.translate(edit, &mut ahead.pending, key) else {
                    continue;
                };
                k
            }
        };
        if message.take().is_some() {
            changed = true;
            let onward = visit.onward.take();
            let behind = behind.take();
            if behind.is_some() && matches!(key, Key::Enter | Key::Byte(b' ')) {
                message = behind;
                continue;
            }
            if key == Key::Enter {
                match onward {
                    Some(true) if index + 1 < opt.files.len() => {
                        return Ok(Action::File(index + 1))
                    }
                    Some(true) => message = say("No next file"),
                    Some(false) if index > 0 => return Ok(Action::File(index - 1)),
                    Some(false) => message = say("No previous file"),
                    None => (),
                }
                continue;
            }
            // A space only takes the message away. Any other key is a command.
            if key == Key::Byte(b' ') {
                continue;
            }
        }
        let mut new_search = editing.is_some();
        let mut repeat = None;
        // A link to go to, and whether to open the one that is selected.
        let mut jump = None;
        let mut opens = false;
        // What an option became, for what depends on it.
        let mut adapt = false;
        let mut pin = None;
        let old_header = opt.header;
        let lit_before = opt.lit();
        if let Some(ask) = editing {
            if std::mem::take(&mut part) {
                match key {
                    Key::Byte(digit @ b'1'..=b'5') => search::toggle(&mut modifiers, digit),
                    _ => display.bell(opt, false)?,
                }
                draw_line(display, ask, &modifiers, &editor)?;
                continue;
            }
            // Only the first keys are switches of a search.
            if editor.text().is_empty() {
                if let Some(flag) = ask.switch(&key, &modifiers) {
                    search::toggle(&mut modifiers, flag);
                    draw_line(display, ask, &modifiers, &editor)?;
                    continue;
                }
                if key == Key::Byte(19) && matches!(ask, Ask::Search(_)) {
                    part = true;
                    display.prompt(PART, b"")?;
                    continue;
                }
                if key == Key::Byte(16) && matches!(ask, Ask::Shell(_) | Ask::Pipe(..)) {
                    quiet = !quiet;
                    continue;
                }
            }
            editor.names = ask.takes_names();
            editor.command = ask.is_command();
            let edited = editor.key(key, ask.past(visit));
            if edited == Edited::Bell {
                display.bell(opt, false)?;
                continue;
            }
            if edited == Edited::Nothing {
                continue;
            }
            if edited == Edited::Cancel {
                editing = None;
                editor.take();
                number.clear();
                changed = true;
                continue;
            }
            if edited == Edited::Done {
                let line = editor.take();
                editing = None;
                changed = true;
                match ask {
                    Ask::Examine => {
                        if !line.is_empty() && visit.typed.last() != Some(&line) {
                            visit.typed.push(line.clone())
                        }
                        let before = opt.previous.as_deref();
                        let line = command::parts(&line, &here, before, true);
                        let mut files = opt.examine(&command::text(&line));
                        if files.is_empty() {
                            continue;
                        }
                        filename |= files.len() > 1;
                        // One that is being read, or that is the only one, opens later.
                        let known = |opt: &Options, file: &OsString| {
                            names::find(&opt.files, file)
                                .is_some_and(|at| at == index || files.len() == 1)
                        };
                        let mut input = None;
                        let mut troubles = Vec::new();
                        let mut there = Vec::new();
                        for file in &files {
                            // Nor does one open early that this would take text from.
                            if !known(opt, file) && !input::read_once(file, opt) {
                                match opened(
                                    InputFile::examine(file, opt),
                                    opt,
                                    display,
                                    ahead.decoder,
                                )? {
                                    Opened::File(file) if there.is_empty() => input = Some(file),
                                    Opened::File(_) => (),
                                    Opened::Trouble(e) => {
                                        troubles.push(open_trouble(file, &e));
                                        continue;
                                    }
                                    Opened::Left(key) => {
                                        pending_input = Some(key);
                                        break;
                                    }
                                }
                            }
                            there.push(file.clone());
                        }
                        if pending_input.is_some() {
                            continue;
                        }
                        files = there;
                        filename |= !troubles.is_empty();
                        if files.is_empty() {
                            message = troubles.pop().and_then(say);
                        }
                        // The others are told before the first file is there.
                        for trouble in troubles {
                            let text = say(trouble).unwrap_or_default();
                            display.say(&text)?;
                            match ahead.decoder.read(&mut display.tty, Duration::MAX)? {
                                Input::Eof => return Ok(Action::Quit),
                                Input::Signal(sig) if sig != SIGINT => {
                                    return Ok(Action::Signal(sig))
                                }
                                _ => (),
                            }
                        }
                        let (place, new) = names::enlist(&mut opt.files, index, &files);
                        if new > 0 {
                            // The list is no longer the one of a tag.
                            opt.tag = None
                        }
                        // The file on the screen stays as it is.
                        if place != index {
                            return Ok(match input {
                                Some(input) => Action::Examine(place, input),
                                None => Action::File(place),
                            });
                        }
                        continue;
                    }
                    Ask::Filter => {
                        unread = None;
                        bottom_align = false;
                        number.clear();
                        let first = layout.covered(src, top)?;
                        if line.is_empty() {
                            opt.filters.clear();
                            visit.filtered = false;
                        } else {
                            visit.history.add_search(&line, opt);
                            visit.filtered = true;
                            // Only ! and the control characters are switches here.
                            modifiers.push(search::LITERAL);
                            match Search::new(&line, false, opt, &modifiers) {
                                Ok(filter) => opt.filters.push(filter),
                                Err(_) => {
                                    message = say("Invalid pattern");
                                    continue;
                                }
                            }
                        }
                        opt.filters_changed += 1;
                        filtered = true;
                        covered = Some(first);
                        continue;
                    }
                    Ask::First => {
                        opt.every_file(&line);
                        continue;
                    }
                    Ask::Log(over) => {
                        if line.is_empty() {
                            message = say(settings::logging(opt));
                            continue;
                        }
                        if src.has_log() {
                            message = say("Log file is already in use");
                            continue;
                        }
                        let before = opt.previous.as_deref();
                        let text = command::text(&command::parts(&line, &here, before, true));
                        let mut found = opt.examine(&text);
                        let name = match found.pop() {
                            Some(name) if found.is_empty() => name,
                            _ => names::os(text.trim_ascii().to_vec()),
                        };
                        match shell::open_log(display, ahead.decoder, opt, src, name, over)? {
                            shell::Log::Refused(why) => message = say(why),
                            shell::Log::Quit => return Ok(Action::Quit),
                            _ => (),
                        }
                        continue;
                    }
                    Ask::Shell(_) | Ask::Pipe(..) => {
                        number.clear();
                        visit.history.add_shell(&line, opt);
                        let (mark, mut command) = match ask {
                            Ask::Shell(b'#') => {
                                let info = PromptInfo {
                                    opt,
                                    page: &page,
                                    index,
                                    first: false,
                                    shift,
                                    height: full,
                                    uri: None,
                                };
                                (b'#', command::Command::new(&info.parts(src, &line)?))
                            }
                            // `!!` is the last command once more.
                            Ask::Shell(mark) if line.starts_with(b"!") => {
                                (mark, visit.shell.clone())
                            }
                            _ => {
                                let before = opt.previous.as_deref();
                                let line = command::parts(&line, &here, before, false);
                                let mark = if let Ask::Pipe(..) = ask { b'|' } else { b'!' };
                                (mark, command::Command::new(&line))
                            }
                        };
                        if mark == b'!' {
                            visit.shell.clone_from(&command);
                        }
                        let section = match ask {
                            Ask::Pipe(start, end) => Some(shell::Section { src, start, end }),
                            _ => None,
                        };
                        // A hyphen in front keeps the command off the terminal.
                        let silent = mark != b'|' && command.is_silent();
                        let said = if silent || command.line.is_empty() {
                            Vec::new()
                        } else {
                            let shown = layout::printable(&command.shown);
                            [b"!", shown.as_slice(), b"\r\n"].concat()
                        };
                        bottom_align = false;
                        shell::run(display, opt, &command, &said, section)?;
                        filename |= mark != b'|';
                        if mark == b'|' && !quiet {
                            message = say("|done");
                            display.notice(opt, message.as_deref().unwrap_or_default())?;
                            changed = false;
                        } else if !quiet {
                            pending_input = shell::done(display, ahead.decoder, &[mark])?;
                        }
                        continue;
                    }
                    Ask::Tag if line.is_empty() => continue,
                    // tags replaces the file list only on a successful lookup.
                    Ask::Tag => match opt.tags(&line) {
                        Ok(addresses) => return Ok(Action::Tag(addresses)),
                        Err(e) => {
                            message = say(match e.kind() {
                                io::ErrorKind::PermissionDenied => "tags support is not available",
                                _ => tag_trouble(&e),
                            });
                            continue;
                        }
                    },
                    Ask::Value(named, _) => {
                        if let Step::Say(text) = named.assign(opt, &line) {
                            message = say(text);
                            still = true;
                        }
                        adapt = true;
                        // The header starts at the first line on the screen
                        // if the value does not name a line.
                        pin = Some(
                            line.split(|&c| c == b',')
                                .nth(2)
                                .is_none_or(<[_]>::is_empty),
                        );
                    }
                    Ask::Search(mark) => {
                        if line.is_empty() {
                            // The last pattern, as n does it.
                            let last = || visit.last_search(opt).ok().flatten();
                            if let Some(query) = search.take().or_else(last) {
                                let mut query = query;
                                query.refused = true;
                                let again = query.again(mark == b'?', opt, &modifiers);
                                let refused = again.is_none();
                                *search = Some(again.unwrap_or(query));
                                if refused {
                                    message = say(REFUSED);
                                    number.clear();
                                    continue;
                                }
                                new_search = modifiers.contains(&b'F');
                            }
                        } else {
                            visit.history.add_search(&line, opt);
                            visit.filtered = false;
                            match Search::new(&line, mark == b'?', opt, &modifiers) {
                                Ok(query) => *search = Some(query),
                                Err(_) => {
                                    message = say("Invalid pattern");
                                    number.clear();
                                    continue;
                                }
                            }
                        }
                        repeat = Some(Repeat {
                            count: count(&std::mem::take(&mut number)).max(1),
                            reverse: false,
                            across: false,
                        });
                    }
                }
            } else if let (Ask::Search(mark), true) = (ask, opt.incremental) {
                // Without a pattern, the screen stays where the last one led.
                let query = Search::new(editor.text(), mark == b'?', opt, &modifiers);
                if editor.text().is_empty() {
                    if let Some(search) = search {
                        search.hidden = true
                    }
                } else if let Ok(query) = query {
                    *search = Some(query);
                    repeat = Some(Repeat {
                        count: 1,
                        reverse: false,
                        across: false,
                    })
                }
            } else {
                draw_line(display, ask, &modifiers, &editor)?;
                continue;
            }
        } else if let Some(wait) = waiting.take() {
            changed = true;
            let n = count(&number);
            if !matches!(wait, Wait::Escape | Wait::Brackets(..) | Wait::Pipe) {
                number.clear();
            }
            let files = opt.files.len();
            let lit = opt.lit();
            match (wait, key) {
                (Wait::Option(mut dialog), key) => match dialog.key(opt, &key) {
                    // These show at once what they do to the matches.
                    Step::Say(text) if lit != opt.lit() => {
                        message = say(text);
                        // -g is about the search that comes next.
                        if let Some(query) = search.as_mut().filter(|_| opt.one_match) {
                            query.hit = None
                        }
                        adapt = true;
                    }
                    Step::More => waiting = Some(Wait::Option(dialog)),
                    Step::Bell => {
                        display.bell(opt, false)?;
                        waiting = Some(Wait::Option(dialog));
                    }
                    Step::Leave => (),
                    Step::Done => adapt = true,
                    Step::Say(text) => {
                        message = say(text);
                        still = true;
                        adapt = true;
                    }
                    Step::Ask(named, _) if named.setting.letters == b"t" => {
                        editing = Some(Ask::Tag)
                    }
                    Step::Ask(named, _) if matches!(named.setting.letters, b"o" | b"O") => {
                        match log_trouble(opt, src) {
                            Some(why) => message = say(why),
                            None => editing = Some(Ask::Log(named.setting.letters == b"O")),
                        }
                    }
                    Step::Ask(named, ask) => editing = Some(Ask::Value(named, ask)),
                },
                (Wait::Colon, Key::Byte(c)) => match c {
                    b'n' if index + n.max(1) < files => return Ok(Action::File(index + n.max(1))),
                    b'n' if n > 1 => message = say("No (N-th) next file"),
                    b'n' => message = say("No next file"),
                    // The help follows the file that it was opened from.
                    b'p' if index + usize::from(help) >= n.max(1) => {
                        return Ok(Action::File(index + usize::from(help) - n.max(1)))
                    }
                    b'p' if n > 1 => message = say("No (N-th) previous file"),
                    b'p' => message = say("No previous file"),
                    b'q' | b'Q' => return Ok(Action::Quit),
                    b'e' if opt.closed.has(Feature::Examine) => message = say(MISSING),
                    b'e' => editing = Some(Ask::Examine),
                    b't' => editing = Some(Ask::Tag),
                    b'x' if !help && n.max(1) == index + 1 => (),
                    b'x' if n.max(1) <= files => return Ok(Action::File(n.max(1) - 1)),
                    b'x' => message = say("No such file"),
                    b'd' if !help && files > 1 => return Ok(Action::Remove),
                    b'f' if !help => message = say(position(opt, &page, index, shift, full, src)?),
                    _ => display.bell(opt, false)?,
                },
                (Wait::Zed, Key::Byte(b'Z')) => return Ok(Action::Quit),
                (Wait::CtrlX, Key::Byte(24)) => waiting = Some(Wait::Mark(b'\'')),
                (Wait::CtrlX, Key::Byte(22)) if opt.closed.has(Feature::Examine) => {
                    message = say(MISSING)
                }
                (Wait::CtrlX, Key::Byte(22)) => editing = Some(Ask::Examine),
                (Wait::Link, Key::Byte(c @ (b'n' | b'p' | 14 | 16))) => {
                    let forward = matches!(c, b'n' | 14);
                    let selected = visit.link_in(&here);
                    let mut hunt = links::Hunt { opt, src, display };
                    match hunt.step(&page, body, selected, forward, n.max(1))? {
                        Some(link) => {
                            let uri = layout::printable(&link.uri);
                            message = say([b"Link: ", uri.as_slice()].concat());
                            jump = Some(link.clone());
                            visit.link = Some((here.clone(), link));
                        }
                        None => message = say(NO_LINK),
                    }
                }
                (Wait::Link, Key::Byte(b'l' | 12)) => match visit.link_in(&here) {
                    Some(link) => jump = Some(link.clone()),
                    None => message = say(UNSELECTED),
                },
                (Wait::Link, Key::Byte(15)) => {
                    if opt.closed.has(Feature::Osc8) {
                        message = say(MISSING)
                    } else if visit.link_in(&here).is_some() {
                        opens = true
                    } else {
                        message = say(UNSELECTED)
                    }
                }
                (Wait::Mouse(event), _) => {
                    let down = matches!(event, mouse::Event::Down) ^ (opt.mouse == 2);
                    // The file can be shorter by now.
                    let place = |row: usize, src: &Source| {
                        let place = drawn.get(row + display.raised).copied().flatten();
                        place.filter(|place| place.0 < src.len)
                    };
                    match event {
                        mouse::Event::Up | mouse::Event::Down => {
                            number = opt.wheel.to_string().into_bytes();
                            let key = if down { b'j' } else { b'k' };
                            pending_input = Some(Input::Key(Key::Byte(key)));
                        }
                        mouse::Event::Press(0, row) => {
                            if let Some((at, _)) = place(row, src) {
                                clicked = Some(row);
                                visit.marks.insert(b'#', (here.clone(), at, false));
                                marks = visit.marks_in(&here);
                            }
                        }
                        mouse::Event::Release(0, row, column) => {
                            let link = match place(row, src) {
                                Some(place) => links::at(&layout, src, place, column)?,
                                None => None,
                            };
                            if let Some(link) = link {
                                let same = |old: &Selected| old.place() == link.place();
                                if visit.link_in(&here).is_some_and(same) {
                                    if opt.closed.has(Feature::Osc8) {
                                        message = say(MISSING)
                                    } else {
                                        opens = true
                                    }
                                } else {
                                    let uri = layout::printable(&link.uri);
                                    message = say([b"Link: ", uri.as_slice()].concat());
                                    visit.link = Some((here.clone(), link));
                                }
                            }
                        }
                        // The same as '#, whatever a key file makes of these keys.
                        mouse::Event::Release(2, ..) => {
                            waiting = Some(Wait::Mark(b'\''));
                            ahead.pending.queue.push_front(Key::Byte(b'#'));
                        }
                        _ => (),
                    }
                }
                // Escape is no mark, and the question stays.
                (Wait::Pipe, Key::Escape) => waiting = Some(Wait::Pipe),
                (Wait::Pipe, key) => {
                    let start = top.byte;
                    let end = page.offsets.last().copied().unwrap_or(start);
                    let end = src.next(end, false)?;
                    let place = match key {
                        Key::Enter | Key::Byte(b'.') => Ok((start, end)),
                        Key::Byte(b'^') => Ok((0, end)),
                        Key::Byte(b'$') => Ok((start, src.len)),
                        Key::Byte(id) => {
                            let at = match id {
                                b'\'' => Some(last.unwrap_or_default().byte),
                                id => marks.get(&id).map(|mark| mark.0),
                            };
                            match at {
                                Some(at) if at < start => Ok((at, end)),
                                Some(at) if at == start => Ok((start, end)),
                                Some(at) => Ok((start, src.next(at, false)?)),
                                None if id.is_ascii_alphabetic() || id == b'\'' => {
                                    Err(b"Mark not set".to_vec())
                                }
                                None => {
                                    let letter = layout::printable(&[id]);
                                    Err([b"Invalid mark letter ", letter.as_slice()].concat())
                                }
                            }
                        }
                        _ => Err(b"Mark not set".to_vec()),
                    };
                    match place {
                        Ok((start, end)) => {
                            quiet = false;
                            editing = Some(Ask::Pipe(start, end));
                        }
                        Err(why) => message = say(why),
                    }
                }
                (Wait::Brackets(forward, first), Key::Byte(c)) => match first {
                    None => waiting = Some(Wait::Brackets(forward, Some(c))),
                    Some(open) => {
                        let pair = [open, c];
                        let n = count(&std::mem::take(&mut number)).max(1);
                        match layout.bracket(src, &page, pair, forward, n)? {
                            Ok((to, line)) => {
                                last = Some(top);
                                top = to;
                                bottom_align = false;
                                unread = opt.unread.then_some(line);
                            }
                            Err(why) => message = say(why),
                        }
                    }
                },
                (Wait::Mark(cmd), Key::Escape) => waiting = Some(Wait::Mark(cmd)),
                (Wait::Mark(cmd @ (b'm' | b'M' | b'u')), Key::Byte(id))
                    if id.is_ascii_alphabetic() || id == b'#' =>
                {
                    bottom_align = false;
                    if id == b'#' {
                        clicked = None;
                    }
                    let row = match cmd {
                        b'm' => Some(layout.covered(src, top)?),
                        b'M' => Some(layout.back(src, page.next, 1)?),
                        _ => None,
                    };
                    if let Some(row) = row {
                        let at = layout.start(src, row)?;
                        visit.marks.insert(id, (here.clone(), at, cmd == b'M'));
                    } else {
                        visit.marks.remove(&id);
                    }
                    marks = visit.marks_in(&here);
                }
                (Wait::Mark(cmd), Key::Byte(id)) => {
                    let before = top;
                    if cmd == b'\'' {
                        bottom_align = false;
                        unread = None;
                    }
                    match (cmd, id) {
                        (b'm' | b'M', b'\'') => {
                            last = Some(top);
                            continue;
                        }
                        (b'u', b'\'') | (b'\'', b'.') => (),
                        // Measured: without an earlier place, the start of the text comes to the
                        // row of -j.
                        (b'\'', b'\'') => {
                            top = last.unwrap_or(Position {
                                lead: opt.target(full).saturating_sub(header_rows),
                                ..Position::at(body)
                            })
                        }
                        (b'\'', b'^') => top = Position::at(body),
                        (b'\'', b'$') => {
                            waiting_end = true;
                            last = Some(top);
                        }
                        // The line that a click marked goes back to its row.
                        (b'\'', b'#') if clicked.is_some() && marks.contains_key(&id) => {
                            let to = Position::at(marks[&id].0);
                            let row = clicked.unwrap_or(0);
                            top = layout.back(src, to, row.saturating_sub(header_rows))?;
                        }
                        (b'\'', b'a'..=b'z' | b'A'..=b'Z' | b'#') => match marks.get(&id) {
                            Some(&(at, true)) => {
                                let row = layout.locate(src, at)?;
                                let end = layout.page(src, row, 1)?.next;
                                top = layout.back(src, end, height)?
                            }
                            Some(&(at, false)) => {
                                let at = layout.locate(src, at)?;
                                top = layout.uncovered(src, at)?
                            }
                            None => {
                                let other = visit.marks.get(&id).and_then(|(file, at, low)| {
                                    let i = opt.files.iter().position(|f| f == file)?;
                                    Some((i, file.clone(), *at, *low))
                                });
                                if let Some((i, file, at, low)) = other {
                                    visit.places.insert(file, Position::at(at));
                                    visit.marked = Some(low);
                                    return Ok(Action::File(i));
                                }
                                // A mark of an earlier session is in a file that is
                                // not on the list.
                                if let Some((file, at, low)) = visit.marks.get(&id).cloned() {
                                    if opt.closed.has(Feature::Examine) {
                                        message = say(MISSING);
                                        continue;
                                    }
                                    let input = InputFile::examine(&file, opt);
                                    match opened(input, opt, display, ahead.decoder)? {
                                        Opened::File(input) => {
                                            visit.places.insert(file.clone(), Position::at(at));
                                            visit.marked = Some(low);
                                            opt.tag = None;
                                            let file = std::slice::from_ref(&file);
                                            let to = names::enlist(&mut opt.files, index, file);
                                            return Ok(Action::Examine(to.0, input));
                                        }
                                        Opened::Trouble(e) => {
                                            message = say(open_trouble(&file, &e));
                                            filename = true;
                                        }
                                        Opened::Left(key) => pending_input = Some(key),
                                    }
                                    continue;
                                }
                                message = say("Mark not set")
                            }
                        },
                        _ => {
                            let letter = layout::printable(&[id]);
                            message = say([b"Invalid mark letter ".as_slice(), &letter].concat())
                        }
                    }
                    if top != before {
                        if !near(&layout, src, &page, before, top)? {
                            last = Some(before)
                        }
                    } else if cmd == b'\'' && message.is_none() && !waiting_end {
                        display.bell(opt, true)?
                    }
                }
                (Wait::Escape, key) => {
                    // A number stays for the shifts that follow.
                    let keep = n != 0 && matches!(key, Key::Byte(b'(' | b')'));
                    let amount = if keep {
                        n
                    } else {
                        opt.shift.size(width, width / 2)
                    };
                    if matches!(key, Key::Byte(b'(' | b')' | b'{' | b'}')) {
                        unread = None;
                    }
                    bottom_align &=
                        !matches!(key, Key::Byte(b'(' | b')' | b'{' | b'}' | b'u' | b'U'));
                    let command = match key {
                        Key::Byte(b')') => {
                            shift = shift.saturating_add(amount);
                            None
                        }
                        Key::Byte(b'(') => {
                            shift = shift.saturating_sub(amount);
                            None
                        }
                        Key::Byte(b'{') => {
                            shift = 0;
                            None
                        }
                        Key::Byte(b'}') => {
                            shift = layout.widest(src, top)?.saturating_sub(layout.columns());
                            None
                        }
                        Key::Byte(b'n' | b'N') => {
                            repeat = Some(Repeat {
                                count: n.max(1),
                                reverse: key == Key::Byte(b'N'),
                                across: true,
                            });
                            None
                        }
                        Key::Byte(b'u') => {
                            match search {
                                Some(search) if !(search.cleared || search.of_filter) => {
                                    search.hidden = !search.hidden
                                }
                                _ => message = say("No previous regular expression"),
                            }
                            None
                        }
                        Key::Byte(b'U') => {
                            if let Some(search) = search {
                                search.hidden = true;
                                search.cleared = true;
                            }
                            None
                        }
                        Key::Byte(b'm') => {
                            waiting = Some(Wait::Mark(b'u'));
                            None
                        }
                        Key::Byte(c @ (2 | 6)) => {
                            waiting = Some(Wait::Brackets(c == 6, None));
                            continue;
                        }
                        Key::Byte(b'F') => {
                            following = true;
                            to_end = true;
                            unread = None;
                            last = Some(top);
                            until = match &*search {
                                Some(query) => Some(query.onward(src, src.len, 1, display, opt)?),
                                None => None,
                            };
                            None
                        }
                        Key::Byte(b'G') => {
                            last = Some(top);
                            top = layout.bottom(src)?;
                            None
                        }
                        Key::Byte(mark @ (b'/' | b'?')) => {
                            editing = Some(Ask::Search(mark));
                            modifiers.clone_from(&opt.modifiers);
                            if !modifiers.contains(&b'E') {
                                search::toggle(&mut modifiers, b'E')
                            }
                            continue;
                        }
                        // The rest are other names of plain commands.
                        Key::Byte(b'v') => Some(Key::Byte(b'b')),
                        Key::Byte(b'<') => Some(Key::Byte(b'g')),
                        Key::Byte(b'>') => Some(Key::Byte(b'G')),
                        Key::Byte(b' ') => {
                            let to = beyond(&layout, src, top, if n == 0 { step } else { n })?;
                            if to == top {
                                display.bell(opt, true)?
                            }
                            top = to;
                            None
                        }
                        _ => {
                            display.bell(opt, false)?;
                            None
                        }
                    };
                    if let Some(key) = command {
                        pending_input = Some(Input::Key(key));
                        continue;
                    }
                    if keep {
                        opt.shift = Amount::Fixed(isize::try_from(n).unwrap_or(isize::MAX))
                    }
                    number.clear();
                }
                _ => display.bell(opt, false)?,
            }
            if repeat.is_none() && !adapt && jump.is_none() && !opens {
                continue;
            }
        } else {
            let digit = matches!(key, Key::Byte(b'0'..=b'9'))
                || key == Key::Byte(b'.') && !number.contains(&b'.');
            if let Key::Byte(d) = key {
                if digit {
                    number.push(d);
                    // The commands of + come before the first screen.
                    if display.drawn {
                        display.prompt(&[b":", number.as_slice()].concat(), b"")?
                    }
                    continue;
                }
            }
            if !number.is_empty() {
                match key {
                    // Measured: these move in the number.
                    Key::Home => {
                        display.prompt(b":", &number)?;
                        continue;
                    }
                    Key::End => {
                        display.prompt(&[b":", number.as_slice()].concat(), b"")?;
                        continue;
                    }
                    Key::Backspace => {
                        number.pop();
                        changed = true;
                        continue;
                    }
                    Key::Byte(7 | 21) => {
                        number.clear();
                        changed = true;
                        continue;
                    }
                    _ => (),
                }
            }
            // These take another key, and the number stays for it.
            let wait = match key {
                Key::Byte(b':') => Some(Wait::Colon),
                Key::Escape => Some(Wait::Escape),
                Key::Byte(b'Z') => Some(Wait::Zed),
                Key::Byte(24) => Some(Wait::CtrlX),
                Key::Byte(15) => Some(Wait::Link),
                Key::Byte(b'|') if !opt.closed.has(Feature::Pipe) => Some(Wait::Pipe),
                Key::Byte(cmd @ (b'm' | b'M' | b'\'')) => Some(Wait::Mark(cmd)),
                Key::Byte(b'-') => Some(Wait::Option(Dialog::new(false))),
                Key::Byte(b'_') => Some(Wait::Option(Dialog::new(true))),
                _ => None,
            };
            if let Some(wait) = wait {
                changed = true;
                waiting = Some(wait);
                continue;
            }
            if let Key::Byte(mark @ (b'/' | b'?')) = key {
                let ask = Ask::Search(mark);
                editing = Some(ask);
                modifiers.clone_from(&opt.modifiers);
                draw_line(display, ask, &modifiers, &editor)?;
                continue;
            }
            let ask = match key {
                Key::Byte(b'&') => Some(Ask::Filter),
                Key::Byte(b'+') => Some(Ask::First),
                Key::Byte(b'E') if !opt.closed.has(Feature::Examine) => Some(Ask::Examine),
                Key::Byte(mark @ (b'!' | b'#')) if !opt.closed.has(Feature::Shell) => {
                    Some(Ask::Shell(mark))
                }
                Key::Byte(b's') => match log_trouble(opt, src) {
                    Some(why) => {
                        message = say(why);
                        number.clear();
                        changed = true;
                        continue;
                    }
                    None => Some(Ask::Log(false)),
                },
                _ => None,
            };
            if let Some(ask) = ask {
                editing = Some(ask);
                modifiers.clear();
                quiet = false;
                draw_line(display, ask, &modifiers, &editor)?;
                continue;
            }
            let typed = std::mem::take(&mut number);
            // The digits stood where the prompt belongs.
            changed |= !typed.is_empty();
            let n = count(&typed);
            let default = |v| if n == 0 { v } else { n };
            let key = if n != 0 && matches!(key, Key::Byte(b'G' | b'>')) {
                Key::Byte(b'g')
            } else {
                key
            };
            let before = top;
            match key {
                Key::Byte(b'q' | b'Q') => {
                    return Ok(if ahead.pending.status == 0 {
                        Action::Quit
                    } else {
                        Action::Status(ahead.pending.status)
                    })
                }
                Key::Byte(b'h' | b'H') if !help => {
                    let mut inner = Visit {
                        later: true,
                        ..Visit::default()
                    };
                    std::mem::swap(&mut inner.history, &mut visit.history);
                    let filters = std::mem::take(&mut opt.filters);
                    unread = None;
                    let help = &mut Source::text_of(options::HELP.as_bytes(), opt)?;
                    let header = std::mem::take(&mut opt.header);
                    let columns = std::mem::take(&mut opt.columns);
                    let action = view(
                        opt,
                        index,
                        help,
                        &mut inner,
                        None,
                        display,
                        ahead.decoder,
                        None,
                        true,
                        &mut None,
                    )?;
                    std::mem::swap(&mut inner.history, &mut visit.history);
                    opt.filters = filters;
                    opt.header = header;
                    opt.columns = columns;
                    match action {
                        Action::Quit => (),
                        Action::File(file) if file == index => (),
                        // Another file or tag. The list of files can be a new one.
                        action => return Ok(action),
                    }
                    filename = true;
                    adapt = true;
                }
                Key::Byte(b'=' | 7) if !help => {
                    unread = None;
                    message = say(position(opt, &page, index, shift, full, src)?)
                }
                Key::Byte(b'n' | b'N') => {
                    repeat = Some(Repeat {
                        count: default(1),
                        reverse: key == Key::Byte(b'N'),
                        across: false,
                    })
                }
                Key::Byte(b'g' | b'<') | Key::Home => {
                    // A pipe that is still running can have the line to come.
                    let (mut at, mut left) = (0, n.max(1) - 1);
                    pending_input = wait_for(src, opt, display, &mut ahead, |src, _| {
                        while left > 0 && at < src.len {
                            let next = src.next(at, false)?;
                            if next >= src.len {
                                break;
                            }
                            (at, left) = (next, left - 1);
                        }
                        Ok(left == 0 && at < src.len)
                    })?;
                    if pending_input.is_some() {
                        unmet = say(format!("Cannot seek to line number {}", n.max(1)));
                        continue;
                    }
                    // The end of the text counts as a line.
                    let above = src.line(0, n.saturating_sub(2))?;
                    let at = src.line(above, (n > 1).into())?;
                    let beyond = above >= src.len;
                    if n > 1 && beyond && src.eof {
                        message = say(format!("Cannot seek to line number {n}"));
                    } else {
                        top = if n == 0 {
                            // Without a number, -j has no part in it.
                            layout.visible(src, Position::at(body))?
                        } else {
                            layout.named(src, &page, at)?
                        };
                        if top == before {
                            display.bell(opt, true)?
                        }
                        if !src.eof && top.byte >= src.len {
                            // A filter hides all the rest, but the last line can still grow.
                            top = Position::at(src.prev(src.len, false)?)
                        }
                        unread = opt.unread.then_some(at);
                        if !near(&layout, src, &page, before, Position::at(at))? {
                            last = Some(before)
                        }
                    }
                }
                Key::Byte(b'p' | b'%' | b'P') => {
                    let byte = key == Key::Byte(b'P');
                    // A percentage is a part of all that there will be, or of what is there when
                    // the wait is ended.
                    let enough = |src: &mut Source, _: &Display| Ok(byte && n < src.len);
                    pending_input = wait_for(src, opt, display, &mut ahead, enough)?;
                    let given = !byte || !typed.is_empty();
                    if src.len == 0 && src.eof && given {
                        message = say("Cannot seek to that file position");
                        changed = true;
                        continue;
                    }
                    if pending_input.is_some() && byte {
                        unmet = say("Cannot seek to that file position");
                        continue;
                    }
                    let at = if byte { n } else { share(&typed, src.len) };
                    let at = src.prev((at + 1).min(src.len), false)?;
                    top = layout.named(src, &page, at)?;
                    unread = opt.unread.then_some(at);
                    if top == before {
                        display.bell(opt, true)?;
                    } else if !near(&layout, src, &page, before, Position::at(at))? {
                        last = Some(before)
                    }
                }
                Key::Byte(b'G' | b'F' | b'>') | Key::End => {
                    if src.eof && layout.bottom(src)? == top {
                        display.bell(opt, true)?;
                    }
                    following = key == Key::Byte(b'F');
                    waiting_end = !following;
                    to_end = following;
                    unread = None;
                    last = Some(before);
                }
                Key::Right | Key::Left => {
                    unread = None;
                    if n != 0 {
                        opt.shift = Amount::Fixed(isize::try_from(n).unwrap_or(isize::MAX))
                    }
                    let amount = opt.shift.size(width, width / 2);
                    shift = if key == Key::Right {
                        shift.saturating_add(amount)
                    } else {
                        shift.saturating_sub(amount)
                    };
                }
                Key::Byte(b'k' | b'y' | 11 | 16 | 25 | b'u' | 21 | b'b' | 2)
                | Key::PageUp
                | Key::Up => {
                    top = layout.back(src, top, {
                        let delta = match key {
                            Key::Byte(b'k' | b'y' | 11 | 16 | 25) | Key::Up => default(1),
                            Key::Byte(b'u' | 21) => {
                                if n != 0 {
                                    half = n
                                }
                                default(if half == 0 {
                                    (full + 1).div_ceil(2)
                                } else {
                                    half
                                })
                            }
                            _ => default(step),
                        };
                        if delta > limit(opt.back_limit) {
                            display.repaint()
                        }
                        delta
                    })?;
                    if top == before {
                        display.bell(opt, true)?;
                        changed = true;
                        bottom_align = false;
                        continue;
                    }
                    unread = None;
                }
                Key::Byte(b'K' | b'Y' | b'w') => {
                    let delta = if key == Key::Byte(b'w') {
                        default(step)
                    } else {
                        default(1)
                    };
                    unread = None;
                    top = if key == Key::Byte(b'w') {
                        layout.back(src, top, delta)?
                    } else {
                        // Past the start too, as long as a line is on the screen.
                        let to = layout.back_over(src, top, delta)?;
                        match to.lead < height {
                            true => to,
                            // Measured: a single line stays, and more of them start over.
                            false if delta == 1 => before,
                            false => Position::at(to.byte),
                        }
                    };
                    if key == Key::Byte(b'w') && n != 0 {
                        opt.window = isize::try_from(n).unwrap_or(isize::MAX)
                    }
                    if top == before {
                        display.bell(opt, true)?;
                        changed = true;
                        bottom_align = false;
                        continue;
                    }
                    unread = None;
                }
                Key::Byte(b'J') => {
                    if page.end && opt.quit_again && !help {
                        return Ok(Action::Next);
                    }
                    let lines = default(1);
                    top = beyond(&layout, src, top, lines)?;
                    unread = (opt.unread && (lines > step || opt.any_unread && lines > 1))
                        .then_some(page.next.byte);
                    if top == before {
                        display.bell(opt, true)?;
                        changed = true;
                        bottom_align = false;
                        continue;
                    }
                }
                Key::Byte(b' ' | b'z' | b'f' | b'd' | b'j' | b'e' | 4 | 5 | 6 | 14 | 22)
                | Key::Down
                | Key::Enter
                | Key::PageDown => {
                    if page.end && (opt.quit_again && !help) {
                        return Ok(Action::Next);
                    }
                    let lines = match key {
                        Key::Byte(b'j' | b'e' | 5 | 14) | Key::Down | Key::Enter => default(1),
                        Key::Byte(b'd' | 4) => {
                            if n != 0 {
                                half = n
                            }
                            default(if half == 0 {
                                (full + 1).div_ceil(2)
                            } else {
                                half
                            })
                        }
                        _ => default(step),
                    };
                    // Measured: a screen counts as one, however small.
                    let new = match key {
                        Key::Byte(b'j' | b'e' | 5 | 14) | Key::Down | Key::Enter => {
                            lines > step || opt.any_unread && lines > 1
                        }
                        Key::Byte(b'd' | 4) => lines > step || opt.any_unread,
                        _ => true,
                    };
                    let next = (opt.unread && new).then_some(page.next.byte);
                    if top.lead > 0 && page.rows.len() >= full {
                        // Measured: what is over the text goes first, past the end of a short text too.
                        let empty = lines.min(top.lead);
                        top.lead -= empty;
                        unread = next;
                        advance = lines - empty;
                    } else if !page.end {
                        advance = lines;
                        unread = next;
                        if lines > limit(opt.forward_limit) {
                            display.repaint()
                        }
                    } else {
                        display.bell(opt, true)?;
                        changed = true;
                        bottom_align &= src.len > 0;
                        unread = None;
                        continue;
                    }
                    if key == Key::Byte(b'z') && n != 0 {
                        opt.window = isize::try_from(n).unwrap_or(isize::MAX)
                    }
                }
                Key::Byte(c @ (b'{' | b'}' | b'(' | b')' | b'[' | b']')) => {
                    let pair = match c {
                        b'{' | b'}' => *b"{}",
                        b'(' | b')' => *b"()",
                        _ => *b"[]",
                    };
                    let forward = matches!(c, b'{' | b'(' | b'[');
                    match layout.bracket(src, &page, pair, forward, default(1))? {
                        Ok((to, line)) => {
                            top = to;
                            last = Some(before);
                            unread = opt.unread.then_some(line);
                        }
                        Err(why) => message = say(why),
                    }
                }
                Key::Byte(12) => {
                    unread = None;
                    display.repaint()
                }
                Key::Byte(b'r' | 18) => {
                    unread = None;
                    display.repaint()
                }
                Key::Byte(b'R') => {
                    src.reload();
                    display.repaint()
                }
                Key::Byte(b'v') if !help && !opt.closed.has(Feature::Edit) => {
                    if here == "-" {
                        message = say("Cannot edit standard input");
                        changed = true;
                        continue;
                    }
                    let form = opt.env("LESSEDIT").filter(|form| !form.is_empty());
                    let form = form.map_or_else(|| b"%E ?lm+%lm. %g".to_vec(), OsString::into_vec);
                    let info = PromptInfo {
                        opt,
                        page: &page,
                        index,
                        first: false,
                        shift,
                        height: full,
                        uri: None,
                    };
                    let command = command::Command::new(&info.parts(src, &form)?);
                    shell::run(display, opt, &command, b"", None)?;
                    // The editor can have replaced the file.
                    if src.rotated(&here) {
                        let input = InputFile::open(&here, opt);
                        match opened(input, opt, display, ahead.decoder)? {
                            Opened::File(input) => *src = Source::new(input, opt)?,
                            Opened::Trouble(e) => return Err(e),
                            Opened::Left(key) => {
                                pending_input = Some(key);
                                continue;
                            }
                        }
                    } else {
                        src.reload();
                    }
                    src.update()?;
                    top.byte = src.prev((top.byte + 1).min(src.len), false)?;
                    top.row = 0;
                    filename = true;
                }
                Key::Byte(b'V') => message = say(&opt.version),
                Key::Byte(cmd @ (b't' | b'T')) => {
                    let more = if cmd == b't' {
                        index + 1 < opt.files.len()
                    } else {
                        index > 0
                    };
                    message = match (opt.tag.is_some() && more, cmd) {
                        (true, b't') => return Ok(Action::Next),
                        (true, _) => return Ok(Action::File(index - 1)),
                        (false, b't') => say("No next tag"),
                        _ => say("No previous tag"),
                    }
                }
                // LESSSECURE turns these off.
                Key::Byte(b'!' | b'#' | b'|' | b'v' | b'E') => message = say(MISSING),
                _ => {
                    display.bell(opt, false)?;
                    // Measured: an empty text is drawn from row one then.
                    bottom_align &= src.len > 0;
                    changed = true;
                    continue;
                }
            }
        }
        if let Some(link) = visit.link_in(&here).filter(|_| opens).cloned() {
            if let Some(id) = link.uri.strip_prefix(b"#") {
                let mut hunt = links::Hunt { opt, src, display };
                match hunt.named(id, &link, body)? {
                    Some((found, above)) => {
                        jump = Some(found);
                        if above {
                            message = say("Search hit bottom; continuing at top")
                        }
                    }
                    None => message = say(NO_LINK),
                }
            } else {
                let mut opener = links::opener(opt, &link.uri);
                if let Opener::Ask(form) = &opener {
                    let info = PromptInfo {
                        opt,
                        page: &page,
                        index,
                        first: false,
                        shift,
                        height: full,
                        uri: Some(&link.uri),
                    };
                    let handler = info.parts(src, form)?;
                    opener = links::ask(display, opt, &handler)?;
                }
                match opener {
                    Opener::Refused(why) => message = say(why),
                    // A handler writes no other handler.
                    Opener::Ask(_) => (),
                    Opener::Run(form) => {
                        let command = command::Command::new(&form);
                        shell::run(display, opt, &command, b"", None)?;
                        filename = true;
                        pending_input = shell::done(display, ahead.decoder, b"link ")?;
                    }
                    Opener::File(_) if opt.closed.has(Feature::Examine) => message = say(MISSING),
                    Opener::File(name) => {
                        let file = names::os(name);
                        let known = names::find(&opt.files, &file).is_some();
                        let input = InputFile::examine(&file, opt);
                        match opened(input, opt, display, ahead.decoder)? {
                            Opened::File(input) => {
                                let (place, new) = names::enlist(&mut opt.files, index, &[file]);
                                if new > 0 {
                                    opt.tag = None
                                }
                                if place != index {
                                    return Ok(match known {
                                        false => Action::Examine(place, input),
                                        true => Action::File(place),
                                    });
                                }
                            }
                            Opened::Trouble(e) => message = say(open_trouble(&file, &e)),
                            Opened::Left(key) => pending_input = Some(key),
                        }
                    }
                }
            }
        }
        if let Some(link) = jump {
            let layout = Layout {
                opt,
                width,
                height,
                shift,
                tabs: &tabs,
                header_start,
                header_rows,
                body,
                unread: None,
                underline: None,
                marks: &marks,
                highlight: None,
                link: None,
            };
            let before = top;
            // The row that has the link, which can be inside a long line.
            let mut at = layout.visible(src, Position::at(link.line.max(body)))?;
            let chops = opt.chops() || shift > 0;
            // One that is cut has only one row, which is shifted to the link.
            if at.byte == link.line && !chops {
                at = layout.locate(src, link.place())?
            }
            top = layout.target(src, at)?;
            if chops {
                let end = src.next(link.line, false)?;
                let text = src.text(link.line, end)?;
                let ruler = Ruler { opt, tabs: &tabs };
                shift = search::shift_for(&text, link.text.clone(), ruler, width, shift);
            }
            if !near(&layout, src, &page, before, at)? {
                last = Some(before)
            }
            unread = None;
        }
        if let Some(repeat) = repeat {
            let mut repeat = repeat;
            if search.is_none() {
                let Ok(last) = visit.last_search(opt) else {
                    message = say("Invalid pattern");
                    continue;
                };
                *search = last;
            }
            // The pattern of a filter has no direction to go back from.
            if search.as_ref().is_some_and(|query| query.of_filter) {
                repeat.reverse = false
            }
            let backwards = search.as_ref().is_some_and(|query| query.backwards) ^ repeat.reverse;
            // A filter hides every line, or all the text is above the search.
            let start = if backwards || new_search && !(opt.skip_screen || opt.skip_target) {
                None
            } else if opt.skip_screen && page.next.byte >= src.len || top.byte >= src.len {
                Some(src.len)
            } else {
                Some(filter::forward(opt, src, body)?)
            };
            // The search can be about other files. In a page that is full, less
            // looks behind the last line, and finds nothing there.
            let others = repeat.across
                || search
                    .as_ref()
                    .is_some_and(|query| query.across || query.begin && new_search);
            let full = page.edges(header_rows, height).1.is_some();
            if search.as_ref().is_some_and(|query| query.refused) {
                message = say(REFUSED)
            } else if search.is_some()
                && !others
                && !full
                && src.len > 0
                && start.is_some_and(|start| start >= src.len)
                && src.eof
            {
                message = say("Nothing to search")
            } else if let Some(mut query) = search.take() {
                let layout = Layout {
                    opt,
                    width,
                    height,
                    shift,
                    tabs: &tabs,
                    header_start,
                    header_rows,
                    body,
                    unread: None,
                    underline: None,
                    marks: &marks,
                    highlight: None,
                    link: None,
                };
                unread = None;
                let alone = query.across;
                query.across |= repeat.across;
                query.hidden = query.of_filter;
                let cleared = std::mem::take(&mut query.cleared) || new_search;
                let before = top;
                let shown = layout.frame(src, top)?;
                // A q is part of a pattern only while that is typed.
                ahead.pending.go_to((editing.is_some(), false));
                let view = search::View {
                    index,
                    top,
                    page: &page,
                    layout: &layout,
                    display: &mut *display,
                    ahead: &mut ahead,
                    stop: &mut pending_input,
                };
                let found = query.navigate(src, view, new_search, repeat)?;
                if let Some((_, pos)) = found.filter(|&(file, _)| file == index) {
                    query.hit = Some(pos);
                    // From the first file, or the last one, on.
                    filename |= query.begin && new_search;
                    if !query.keep {
                        let row = layout.locate(src, pos)?;
                        top = if row.row > 0 {
                            layout.target(src, row)?
                        } else {
                            layout.place(src, pos)?
                        };
                    }
                }
                query.across = alone;
                let around = if !query.wrapped.get() {
                    None
                } else if query.backwards ^ repeat.reverse {
                    say("Search hit top; continuing at bottom")
                } else {
                    say("Search hit bottom; continuing at top")
                };
                if found.is_some() && around.is_some() {
                    message.clone_from(&around)
                }
                match found {
                    Some((file, pos)) if file != index => {
                        query.hit = Some(pos);
                        return Ok(Action::Found(file, pos, query));
                    }
                    Some(_) if query.keep => top = before,
                    Some((_, pos)) => {
                        shift = query.visible_shift(
                            src,
                            pos,
                            Ruler { opt, tabs: &tabs },
                            width,
                            shift,
                        )?;
                        if !near(&layout, src, &shown, before, Position::at(pos))? {
                            last = Some(before)
                        }
                    }
                    None => {
                        top = before;
                        if editing.is_none() && pending_input.is_none() {
                            message = say("Pattern not found");
                            behind = around;
                            // ESC-u has nothing to show.
                            query.cleared = cleared;
                        } else if pending_input.is_some() {
                            query.cleared = cleared;
                        }
                    }
                }
                *search = Some(query);
            } else {
                message = say("No previous regular expression")
            }
        }
        if adapt {
            src.adapt(opt);
            tabs.clone_from(&opt.tabs);
            if opt.chops() {
                top.row = 0
            }
            if let Some(query) = search.take() {
                *search = Some(query.renew(opt)?)
            }
            if lit_before != opt.lit() {
                let filters = std::mem::take(&mut opt.filters).into_iter();
                opt.filters = filters.map(|f| f.renew(opt)).collect::<Result<_, _>>()?;
                opt.filters_changed += 1;
            }
            if pin.is_some() || opt.header != old_header {
                // Keep the screen where it is, header and all.
                let mut at = top.byte;
                for _ in 0..old_header {
                    at = src.prev(at, false)?
                }
                if old_header == 0 && opt.header > 0 && pin == Some(true) {
                    opt.header_start = src.number(at)?.unwrap_or(1).saturating_sub(1)
                }
                header_start = src.line(0, opt.header_start)?;
                body = src.line(header_start, opt.header.min(full.saturating_sub(1)))?;
                if opt.header != old_header {
                    top = Position::at(src.line(at, opt.header)?.max(body))
                } else {
                    top.byte = top.byte.max(body)
                }
            }
        }
        if shift > 0 {
            // Lines are cut while they are shifted.
            top.row = 0
        }
        bottom_align = false;
        changed = true;
    }
}

/// What less says to a command that LESSSECURE turned off.
const MISSING: &str = "Command not available";
const NO_LINK: &str = "OSC 8 link not found";
const UNSELECTED: &str = "No OSC8 link selected";
const PART: &[u8] = b"Sub-pattern (1-5):";
/// An empty pattern where the last one cannot be read as the command asks.
const REFUSED: &str = "Please re-enter search pattern";

/// Why there can be no log of the input.
fn log_trouble(opt: &Options, src: &Source) -> Option<&'static str> {
    if !src.pipe {
        Some("Input is not a pipe")
    } else if opt.closed.has(Feature::Logfile) {
        Some("log file support is not available")
    } else {
        None
    }
}

/// A number in front of a command, up to its point.
fn count(digits: &[u8]) -> usize {
    Amount::leading(digits).map_or(0, |(n, _)| n.unsigned_abs())
}

/// The byte that lies `typed` percent into `len`.
fn share(typed: &[u8], len: usize) -> usize {
    let percent: f64 = std::str::from_utf8(typed)
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0.0);
    // A half goes to the even neighbor.
    ((len as f64 * percent.min(100.0)) / 100.0).round_ties_even() as usize
}

/// A scroll limit in lines. -1 is none.
fn limit(n: isize) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

/// The place `lines` further on, where the last line can be at the top.
fn beyond(
    layout: &Layout<'_, '_>,
    src: &mut Source,
    top: Position,
    lines: usize,
) -> io::Result<Position> {
    let next = layout.page(src, top, lines)?.next;
    if next.byte < src.len {
        Ok(next)
    } else {
        layout.back(src, Position::at(src.len), 1)
    }
}

/// Whether a jump is so short that '' does not go back over it: to a line that
/// is on the screen, or to one no more than a screen before it.
fn near(
    layout: &Layout<'_, '_>,
    src: &mut Source,
    page: &Page,
    from: Position,
    to: Position,
) -> io::Result<bool> {
    let order = |at: Position| (at.byte, at.row);
    Ok(if order(to) >= order(from) {
        order(to) < order(page.next)
    } else {
        order(layout.back(src, from, layout.height)?) <= order(to)
    })
}

/// What = and :f say.
fn position(
    opt: &Options,
    page: &Page,
    index: usize,
    shift: usize,
    height: usize,
    src: &mut Source,
) -> io::Result<Vec<u8>> {
    let info = PromptInfo {
        opt,
        page,
        index,
        first: false,
        shift,
        height,
        uri: None,
    };
    info.label(src, b'=')
}

fn execute(mode: Mode, version: &str, argv: impl Iterator<Item = OsString>) -> io::Result<u8> {
    let Some(mut opt) = Options::parse(mode, version, argv)? else {
        return Ok(0);
    };
    let mut addresses = Vec::new();
    let mut visit = Visit {
        printed: !opt.notices.is_empty(),
        ..Visit::default()
    };
    if !opt.more {
        opt.charset = match charset::Charset::from_environment(&opt) {
            Ok(set) => set,
            Err(why) => {
                writeln!(bu_sys::messages(), "{why}")?;
                return Ok(1);
            }
        };
        let given = |name: &str| opt.env(name).filter(|v| !v.is_empty());
        let middle = given("LESSANSIMIDCHARS").map(OsString::into_vec);
        let end = given("LESSANSIENDCHARS").map(OsString::into_vec);
        let fonts = ["LESS_TERMCAP_md", "LESS_TERMCAP_us", "LESS_TERMCAP_so"];
        let fonts = fonts.map(|name| given(name).and_then(style::colors_only));
        opt.fonts = fonts;
        opt.sequences.end = end.unwrap_or_default();
        if let Some(middle) = middle {
            opt.sequences.middle = middle
        }
    }
    if let Some(why) = input::opener_trouble(&opt) {
        writeln!(bu_sys::messages(), "{why}")?;
        opt.no_open = true;
        visit.printed = true;
    }
    let interactive = bu_sys::isatty(io::stdout().as_fd());
    if !interactive {
        // A copy ends in silence when its reader goes away, as cat's does.
        bu_sys::restore_sigpipe();
    }
    if interactive {
        if let Some(term) = std::env::var_os("TERM").filter(|_| !opt.dumb && !opt.more) {
            if term
                .to_str()
                .and_then(bu_screen::entry)
                .is_none_or(|e| e.is_dumb())
            {
                let mut err = bu_sys::messages().lock();
                write!(err, "{}: unsupported terminal: ", mode.name())?;
                err.write_all(term.as_bytes())?;
                writeln!(err)?;
                return Ok(1);
            }
        }
        if let Some(tag) = opt.tag.clone() {
            let refused = if opt.files.is_empty() {
                match opt.tags(&tag) {
                    Ok(found) => {
                        addresses = found;
                        None
                    }
                    Err(e) => Some(tag_trouble(&e)),
                }
            } else {
                Some("No filenames allowed with -t option")
            };
            if let Some(refused) = refused {
                writeln!(bu_sys::messages(), "{refused}")?;
                return Ok(1);
            }
        }
        let typed = bu_sys::isatty(io::stdin().as_fd());
        if typed && opt.files.iter().all(|f| f == "-") {
            if opt.more {
                return Err(io::Error::other("supply a file or pipe standard input"));
            }
            writeln!(
                bu_sys::messages(),
                "Missing filename (\"less --help\" for help)"
            )?;
            return Ok(0);
        }
    }
    if opt.files.is_empty() {
        opt.files.push("-".into())
    }
    if opt.more && interactive {
        return more::run(&opt);
    }
    // Several places of a tag can be in one file.
    if !opt.more && addresses.is_empty() {
        names::once(&mut opt.files);
    }
    if interactive {
        visit.history = History::open(&opt);
        visit.read_marks(&opt.files);
    }
    let mut screen: Option<(Display, Decoder)> = None;
    let status = pages(
        mode,
        &mut opt,
        &mut visit,
        addresses,
        &mut screen,
        interactive,
    );
    if interactive {
        let rows = screen.as_ref().map_or(24, |(display, _)| display.size().0);
        visit.save(&opt, visit.here.as_deref(), rows);
    }
    drop(screen);
    match status? {
        Ended::Status(status) => Ok(status),
        Ended::Signal(sig) => {
            if sig == SIGHUP {
                bu_sys::process::kill(std::process::id() as i32, sig)?;
            }
            Ok(sig as u8)
        }
    }
}

/// How the last file was left.
enum Ended {
    Status(u8),
    Signal(i32),
}

/// Show or copy the files one after another.
fn pages(
    mode: Mode,
    opt: &mut Options,
    visit: &mut Visit,
    mut addresses: Vec<files::Address>,
    screen: &mut Option<(Display, Decoder)>,
    interactive: bool,
) -> io::Result<Ended> {
    let mut i = 0usize;
    let mut status = 0;
    let mut examined = None;
    let mut shown: Option<usize> = None;
    // Standard input can be read only once, so what came from it stays for a return.
    let mut standard = None;
    while let Some(name) = opt.files.get(i) {
        let from_standard = name == "-";
        let held = if from_standard { standard.take() } else { None };
        let mut src: Source = if let Some(src) = held {
            examined = None;
            src
        } else {
            let input = examined.take().map_or_else(
                || {
                    if !opt.more {
                        InputFile::examine(name, opt)
                    } else {
                        InputFile::open(name, opt)
                    }
                },
                Ok,
            );
            let input = match input {
                Ok(input) if interactive && input.waits() => {
                    let (display, decoder) = terminal(screen, opt)?;
                    match opened(Ok(input), opt, display, decoder)? {
                        Opened::File(file) => Ok(file),
                        Opened::Trouble(e) => Err(e),
                        Opened::Left(Input::Signal(SIGINT)) => return Ok(Ended::Status(2)),
                        Opened::Left(Input::Signal(sig)) => return Ok(Ended::Signal(sig)),
                        Opened::Left(_) => break,
                    }
                }
                input => input.and_then(InputFile::settle),
            };
            let mut input = match input {
                Ok(file) => file,
                Err(e) if interactive => {
                    // The file leaves the list. The one before it comes back with
                    // the reason, if there is one.
                    if let Some(back) = shown {
                        visit.message = say(open_trouble(name, &e));
                        visit.onward = Some(i > back);
                        opt.files.remove(i);
                        i = back - usize::from(i < back);
                    } else {
                        report_open(mode, interactive, name, &e)?;
                        visit.printed = true;
                        status = 1;
                        opt.files.remove(i);
                    }
                    if !addresses.is_empty() {
                        addresses.clear();
                        opt.tag = None;
                    }
                    continue;
                }
                Err(e) => {
                    report_open(mode, interactive, name, &e)?;
                    i += 1;
                    continue;
                }
            };
            if !interactive {
                let mut out = bu_sys::stdout();
                if opt.more && opt.files.len() > 1 {
                    writeln!(out, "::::::::::::::")?;
                    out.write_all(name.as_bytes())?;
                    writeln!(out, "\n::::::::::::::")?;
                }
                input.copy(&mut out)?;
                out.flush()?;
                if let Some(why) = opt.show_errors.then(|| input.trouble()).flatten() {
                    writeln!(bu_sys::messages(), "{why}")?;
                }
                i += 1;
                continue;
            }
            if screen.as_ref().is_some_and(|(d, _)| !d.fits(opt)) {
                screen.take();
            }
            if !opt.force && !from_standard && input.is_binary(opt)? {
                let (display, decoder) = terminal(screen, opt)?;
                let shown_name = layout::printable(name.as_bytes());
                let ask = b" may be a binary file.  See it anyway? ".as_slice();
                let ask = [b"\"", shown_name.as_slice(), b"\"", ask].concat();
                match shell::question(display, decoder, opt, &ask)? {
                    Input::Key(Key::Byte(b'y' | b'Y')) => (),
                    Input::Signal(sig) if sig != SIGINT => return Ok(Ended::Signal(sig)),
                    _ => {
                        opt.files.remove(i);
                        if let Some(back) = shown {
                            // Go on in the same direction.
                            if i < back {
                                i = back - 1
                            } else if i == opt.files.len() {
                                visit.message = say("No next file");
                                i = back
                            }
                        } else {
                            status = 1;
                        }
                        continue;
                    }
                }
            }
            Source::new(input, opt)?
        };
        src.adapt(opt);
        let (display, decoder) = terminal(screen, opt)?;
        if let Some((log, over)) = opt.log.take() {
            // Only a pipe has a log.
            let opened = if opt.closed.has(Feature::Logfile) {
                shell::Log::Refused(b"log file support is not available".to_vec())
            } else if src.pipe {
                shell::open_log(display, decoder, opt, &mut src, log, over)?
            } else {
                shell::Log::None
            };
            match opened {
                shell::Log::Refused(why) => {
                    let mut err = bu_sys::messages().lock();
                    err.write_all(&told(&why, io::stderr()))?;
                    writeln!(err)?;
                    visit.printed = true;
                }
                shell::Log::Quit => return Ok(Ended::Status(0)),
                _ => (),
            }
        }
        shown = Some(i);
        status = 0;
        let here = opt.files[i].clone();
        visit.here = Some(here.clone());
        let address = addresses.get(i);
        let action = page_file(opt, i, &mut src, visit, address, display, decoder)?;
        opt.previous = Some(here);
        let quits = match action {
            Action::Quit | Action::Status(_) => true,
            Action::Next => i + 1 >= opt.files.len(),
            _ => false,
        };
        if !matches!(action, Action::Signal(_)) {
            shell::finish_log(display, opt, &mut src, quits)?;
        }
        if let Some(why) = opt.show_errors.then(|| src.trouble()).flatten() {
            display.say(&say(why).unwrap_or_default())?;
            decoder.read(&mut display.tty, Duration::MAX)?;
        }
        if from_standard {
            standard = Some(src);
        }
        visit.later = true;
        if opt.tag.is_none() {
            addresses.clear()
        }
        match action {
            Action::Status(code) => return Ok(Ended::Status(code)),
            Action::Examine(index, input) => {
                // Reuse the successful open, including any LESSOPEN child.
                examined = Some(input);
                i = index
            }
            Action::Tag(found) => {
                addresses = found;
                i = 0
            }
            Action::Found(index, at, q) => {
                visit.found = Some((at, q));
                i = index
            }

            Action::Quit => break,
            Action::Next => i += 1,
            Action::File(index) => i = index,
            Action::Remove => {
                opt.files.remove(i);
                if i < addresses.len() {
                    addresses.remove(i);
                }
                i = i.saturating_sub(1);
                shown = None;
            }
            Action::Signal(sig) => return Ok(Ended::Signal(sig)),
        }
    }
    Ok(Ended::Status(status))
}

/// The terminal, which stays taken from the first file to the last.
fn terminal<'a>(
    screen: &'a mut Option<(Display, Decoder)>,
    opt: &Options,
) -> io::Result<(&'a mut Display, &'a mut Decoder)> {
    let (display, decoder) = match screen.take() {
        Some(both) => screen.insert(both),
        None => screen.insert((Display::new(opt)?, Decoder::whole())),
    };
    Ok((display, decoder))
}

pub fn run_with_args(mode: Mode, version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    match execute(mode, version, argv) {
        Ok(status) => ExitCode::from(status),
        Err(e) => match e.get_ref().and_then(|e| e.downcast_ref::<options::Usage>()) {
            Some(usage) => {
                let name = mode.name();
                let mut err = io::stderr().lock();
                let _ = write!(err, "{name}: ")
                    .and_then(|_| err.write_all(&told(&usage.text, io::stderr())))
                    .and_then(|_| writeln!(err))
                    .and_then(|_| match usage.hint {
                        true => writeln!(err, "Try '{name} --help' for more information."),
                        false => Ok(()),
                    });
                ExitCode::FAILURE
            }
            None => {
                bu_diag::Diagnostics(mode.name()).error(bu_diag::file_error(&e), bu_diag::FAILURE)
            }
        },
    }
}
