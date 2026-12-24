//! Shared less(1) and more(1) pager. Positions pair byte offsets with wrapped rows.
//! Keys, options and prompts follow the manuals and the adjacent captures.
#![forbid(unsafe_code)]
mod display;
mod files;
mod input;
mod keys;
mod layout;
mod options;
mod prompt;
mod search;
mod settings;
mod style;

use bu_screen::{Decoder, Input, Key, Prompt};
use bu_sys::signal::{SIGHUP, SIGINT};
use display::Display;
use input::{InputFile, Source};
use layout::{Layout, Page, Position};
use options::{Amount, Options};
use prompt::PromptInfo;
use search::Search;
use settings::{Dialog, Named, Step};
use std::collections::BTreeMap;
use std::{
    borrow::Cow,
    ffi::{OsStr, OsString},
    io::{self, Write},
    os::{fd::AsFd, unix::ffi::OsStrExt},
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
    Examine(Vec<OsString>, InputFile),
    Tag(Vec<files::Address>),
    Found(usize, usize, Search),
}

#[derive(Default)]
struct Visit {
    later: bool,
    found: Option<(usize, Search)>,
    /// Something stands on the terminal that the first screen would hide.
    printed: bool,
    /// Why another file did not open, for the file that comes back.
    message: Option<Vec<u8>>,
    /// Which way to go on from there: forward or back.
    onward: Option<bool>,
    at: Position,
    /// That line belongs at the bottom of the screen.
    bottom: bool,
    places: BTreeMap<OsString, Position>,
    /// The file and the line of each mark, and whether that line belongs at
    /// the bottom of the screen.
    marks: BTreeMap<u8, (OsString, usize, bool)>,
}
impl Visit {
    fn marks_in(&self, name: &OsStr) -> BTreeMap<u8, (usize, bool)> {
        let marks = self.marks.iter().filter(|(_, mark)| mark.0 == name);
        marks.map(|(&id, mark)| (id, (mark.1, mark.2))).collect()
    }
}

fn open_trouble(name: &OsStr, error: &io::Error) -> Vec<u8> {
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
fn tag_trouble(error: &io::Error) -> &'static str {
    if error.kind() == io::ErrorKind::Other {
        "No such tag in tags file"
    } else {
        "No tags file"
    }
}

/// A message for standard error. A name in it must not send the terminal commands.
fn told(text: &[u8]) -> Cow<'_, [u8]> {
    if bu_sys::isatty(io::stderr().as_fd()) {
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
    let mut msg = Vec::new();
    if more {
        // util-linux more names itself, and a pipe's reader sees status 0.
        msg.extend_from_slice(mode.name().as_bytes());
        msg.extend_from_slice(b": cannot open ");
    }
    msg.extend(open_trouble(name, error));
    if more || interactive {
        let mut err = io::stderr().lock();
        err.write_all(&told(&msg))?;
        err.write_all(b"\n")
    } else {
        msg.push(b'\n');
        let mut out = io::stdout().lock();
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
    Option(Dialog),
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
            Self::Escape | Self::CtrlX => return None,
        })
    }
}

/// A line that someone types at the bottom of the screen.
#[derive(Clone, Copy)]
enum Ask {
    /// `/` or `?`
    Search(u8),
    Examine,
    Tag,
    Value(Named, &'static str),
}
impl Ask {
    fn label(self, flags: &[u8], line: &[u8]) -> Vec<u8> {
        match self {
            Self::Search(mark) => search::edit_label(mark, flags, line),
            Self::Examine => [b"Examine: ", line].concat(),
            Self::Tag => [b"tag: ", line].concat(),
            Self::Value(_, ask) => [ask.as_bytes(), line].concat(),
        }
    }
}

/// `n` and what stands before it: how often, in which direction, and whether
/// to go on in the other files.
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
) -> io::Result<Action> {
    let mut display = Display::new(opt)?;
    let mut decoder = Decoder::default();
    let mut input = None;
    // What stands on the terminal goes away with the first screen.
    if std::mem::take(&mut visit.printed) && !opt.more {
        let mut err = io::stderr().lock();
        err.write_all(b"Press RETURN to continue ")?;
        let key = decoder.read(&mut display.tty, Duration::MAX)?;
        err.write_all(b"\n")?;
        if key != Input::Key(Key::Enter) {
            input = Some(key)
        }
    }
    let name = opt.files[index].clone();
    visit.at = Position::default();
    if opt.more {
        // more starts every file at its beginning.
    } else if visit.later && !opt.all_files && tag.is_none() {
        visit.at = visit.places.get(&name).copied().unwrap_or_default();
    }
    let action = view(
        opt,
        index,
        src,
        visit,
        tag,
        &mut display,
        &mut decoder,
        input,
        false,
    )?;
    visit.places.insert(name, visit.at);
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
) -> io::Result<Action> {
    let mut editor = Prompt::default();
    let mut editing: Option<Ask> = None;
    let mut waiting: Option<Wait> = None;
    let mut search: Option<Search> = None;
    let mut hidden = false;
    let mut first = true;
    let startup = !help && (!visit.later || opt.all_files || opt.more);
    let mut following = startup && opt.follow;
    let mut shift = 0usize;
    let mut top = visit.at;
    // Where '' goes back to.
    let mut last = Position::default();
    let mut skip = if startup { opt.start } else { 0 };
    let mut initial_pattern = startup && opt.pattern.is_some();
    let mut message = visit.message.take();
    // A search or a line number that fails at the start shows no text.
    let mut nothing = false;
    let mut waiting_end = startup && opt.end;
    let mut advance = 0;
    let mut changed = true;
    let mut page_size = opt.lines;
    let mut once = None;
    let mut number = Vec::new();
    let mut half = 0;
    let mut pending_keys = keys::Pending::default();
    if startup {
        decoder.push(&opt.initial)
    }
    let mut header_start = 0;
    let mut body = 0;
    let mut tabs = opt.tabs.clone();
    let mut unread = None;
    let here = opt.files[index].clone();
    let mut marks = visit.marks_in(&here);
    let mut search_origin = top;
    let mut modifiers = Vec::new();
    let mut history = Vec::<Vec<u8>>::new();
    let mut hist_index = 0usize;
    let mut filename = true;
    let mut partial = true;
    let mut setup = false;
    let mut initial_target = None;
    let mut bottom_align = false;
    // What an option became is told under the screen as it was before.
    let mut painted = Vec::new();
    let mut still = false;
    loop {
        visit.at = top;
        if !first && !help && !opt.more {
            // -F is about the first screen, and turns itself off after it.
            opt.quit = false
        }
        let name = &opt.files[index];
        let (rows, width) = display.tty.size();
        let full = once
            .or(page_size)
            .unwrap_or_else(|| rows.saturating_sub(1))
            .max(1);
        let header_rows = opt.header.min(full.saturating_sub(1));
        let height = full - header_rows;
        let step = opt.step(rows, height);
        if following && opt.follow_name && src.rotated(name) {
            *src = Source::new(InputFile::open(name, opt)?, opt)?;
            // A new descriptor already has its current size. An equal-length
            // rotation needs a redraw even when update sees no growth.
            changed = true;
            setup = false;
            waiting_end = true;
            top = Position::default();
        }
        let arrived = if src.pipe || following {
            src.update()?
        } else {
            false
        };
        // Data beyond a full page leaves the page and its prompt as they are.
        if arrived && (following || waiting_end || partial || advance > 0) {
            changed = true
        }
        if following && opt.close && src.pipe && src.eof {
            following = false;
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
                search = Some(q)
            }
            setup = true;
        }
        if first && (src.len != 0 || src.eof) {
            while skip > 0 && top.byte < src.len {
                let end = src.next(top.byte, false)?;
                if end == src.len {
                    break;
                }
                top = Position::at(end);
                skip -= 1;
                if skip == 0 {
                    initial_target = Some(end)
                }
            }
            if skip > 0 && src.eof {
                message = say(format!("Cannot seek to line number {}", opt.start + 1));
                nothing = !opt.more;
                skip = 0;
                top = Position::at(body);
            }
            if let Some(pattern) = opt.pattern.as_deref().filter(|_| initial_pattern) {
                let mut query = Search::new(pattern, false, opt, &opt.modifiers)?;
                if let Some(found) = query.find(src, top.byte, false, display, opt)? {
                    if !query.keep {
                        initial_target = Some(found)
                    }
                    query.hit = Some(found);
                    search = Some(query);
                    initial_pattern = false;
                } else if src.eof {
                    if opt.more {
                        return Err(io::Error::other("pattern not found"));
                    }
                    message = say("Pattern not found");
                    nothing = true;
                    search = Some(query);
                    initial_pattern = false;
                }
            }
        }
        if let (Some(pos), Some(query)) = (initial_target, search.as_ref()) {
            shift = query.visible_shift(src, pos, opt, width, shift)?;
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
            marks: &marks,
            highlight: search.as_ref().filter(|_| !opt.more && !hidden),
        };
        if let Some(at) = initial_target.take() {
            top = layout.place(src, at)?
        }
        if visit.bottom && setup {
            visit.bottom = false;
            let end = src.next(top.byte, false)?;
            top = layout.back(src, Position::at(end), height)?
        }
        if waiting_end || (following && arrived) {
            top = layout.last(src)?;
            waiting_end = !src.eof;
        }
        if advance > 0 {
            let next = layout.page(src, top, advance)?.next;
            if next.byte < src.len || src.eof {
                if next.byte < src.len || opt.more {
                    top = next
                } else {
                    top = layout.last(src)?
                }
                advance = 0;
                changed = true;
            }
        }
        let mut page = layout.frame(src, top)?;
        let pending = (!src.eof
            && (src.len == 0
                || skip > 0
                || initial_pattern
                || opt.file_size
                || (opt.more && page.rows.len() < height && !page.pause)
                || (!opt.more && opt.quit && first && page.next.byte == src.len)))
            || advance > 0;
        if !pending && changed {
            // A key typed before the first screen comes first.
            let quick = first && !opt.more && pending_input.is_none() && message.is_none();
            if quick && opt.quit && page.end && !help && !following && opt.files.len() == 1 {
                let mut out = io::stdout().lock();
                for row in &page.rows {
                    out.write_all(row)?;
                    out.write_all(b"\r\n")?;
                }
                out.flush()?;
                return Ok(Action::Next);
            }
            if first {
                // The first short input scrolls up from the bottom. A jump,
                // a header or a subsequent file paints from row one.
                bottom_align = startup
                    && !visit.later
                    && !opt.more
                    && page.end
                    && top.byte == 0
                    && search.is_none()
                    && opt.header == 0
                    && opt.columns == 0
                    && !opt.clear;
            }
            let info = PromptInfo {
                opt,
                page: &page,
                index,
                first: filename,
                shift,
                height: full,
            };
            let mut label = if let Some(ask) = editing {
                ask.label(&modifiers, editor.line())
            } else if let Some(label) = waiting.as_ref().and_then(Wait::label) {
                label
            } else if let Some(msg) = &message {
                msg.clone()
            } else if !number.is_empty() {
                [b":", number.as_slice()].concat()
            } else if help {
                info.label(src, b'h')?
            } else if following {
                info.label(src, b'w')?
            } else {
                info.label(src, opt.style)?
            };
            if label.is_empty() {
                label.push(b':')
            }
            // Until the page fills or the input ends, the next paint is still
            // the first one.
            partial = !src.eof && page.next.byte >= src.len && (!opt.more || first);
            if !following && !partial && message.is_none() {
                filename = false
            }
            if nothing {
                page.rows = vec![Vec::new(); full];
                nothing = false;
                filename = true;
            }
            if bottom_align && page.rows.len() < full {
                page.rows.splice(
                    0..0,
                    std::iter::repeat_n(Vec::new(), full - page.rows.len()),
                );
            }
            let edit = editing.is_some() || waiting.is_some() || !number.is_empty();
            still &= edit || message.is_some();
            if still {
                page.rows.clone_from(&painted)
            } else {
                painted.clone_from(&page.rows)
            }
            display.show(opt, src, &page, &label, edit)?;
            if opt.more && opt.quit && page.end && !page.pause {
                return Ok(Action::Next);
            }
            // The last screen is there for a moment, and stays under -X.
            if !help && !following && page.end && opt.quit_eof && message.is_none() {
                return Ok(Action::Next);
            }
            first = partial && !opt.more;
            once = None;
            changed = false;
        }
        // Local latency budget matches bu-screen's signal poll bound.
        let timeout = if arrived && !src.eof {
            Duration::ZERO
        } else if !src.eof || following {
            Duration::from_millis(100)
        } else {
            Duration::MAX
        };
        let mapped = pending_input.is_none() && !pending_keys.queue.is_empty();
        let input = if let Some(input) = pending_input.take() {
            input
        } else if let Some(key) = pending_keys.queue.pop_front() {
            Input::Key(key)
        } else {
            decoder.read(&mut display.tty, timeout)?
        };
        // The file can be truncated while we wait for a command. Refresh
        // both ends of the displayed page before using its offsets again.
        if !src.pipe && !following && src.update()? {
            if top.byte >= src.len {
                top = layout.last(src)?;
            }
            page = layout.frame(src, top)?;
            changed = true;
        }
        let layout = Layout {
            highlight: None,
            ..layout
        };
        let key = match input {
            Input::Key(key) => key,
            Input::Eof => return Ok(Action::Quit),
            Input::Signal(SIGINT) if opt.quit_intr => return Ok(Action::Status(2)),
            Input::Signal(SIGINT) if !opt.more => {
                following = false;
                waiting_end = false;
                editing = None;
                waiting = None;
                message = None;
                number.clear();
                editor = Prompt::default();
                display.resume()?;
                display.bell(opt, false)?;
                changed = true;
                continue;
            }
            Input::Signal(SIGINT) => return Ok(Action::Quit),
            Input::Signal(sig) => return Ok(Action::Signal(sig)),
            Input::Timeout => continue,
            Input::Suspend => {
                display.suspend()?;
                changed = true;
                continue;
            }
            Input::Resize => {
                if opt.header > 0 {
                    body = src.line(
                        header_start,
                        opt.header.min(display.tty.size().0.saturating_sub(2)),
                    )?;
                    if top.byte < body {
                        top = Position::at(body)
                    }
                }
                changed = true;
                continue;
            }
        };

        if following {
            if key == keys::byte(opt.intr) {
                following = false;
                waiting_end = false;
                changed = true;
            }
            continue;
        }
        let key = if mapped {
            key
        } else {
            // A digit that goes on with a number is no command.
            let digit = matches!(key, Key::Byte(b'0'..=b'9'));
            if digit && !number.is_empty() && editing.is_none() && waiting.is_none() {
                key
            } else {
                let keys = &opt.keys;
                let Some(k) = keys.translate(editing.is_some(), &mut pending_keys, key) else {
                    continue;
                };
                k
            }
        };
        if message.take().is_some() {
            changed = true;
            let onward = visit.onward.take();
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
        }
        let new_search = editing.is_some();
        let mut repeat = None;
        // What an option became, for what depends on it.
        let mut adapt = false;
        let mut pin = None;
        let old_header = opt.header;
        if let Some(ask) = editing {
            if key == Key::Escape || (key == Key::Backspace && editor.line().is_empty()) {
                if opt.incremental && matches!(ask, Ask::Search(_)) {
                    top = search_origin;
                    search = None
                }
                editing = None;
                editor.clear();
                changed = true;
                continue;
            }
            // Only a leading control key is a less search modifier. Once
            // there is text, leave movement and kill keys to the editor.
            if !opt.more && matches!(ask, Ask::Search(_)) && editor.line().is_empty() {
                if let Key::Byte(c @ (5 | 6 | 11 | 14 | 18 | 23)) = key {
                    let flag = c + 64;
                    if modifiers.contains(&flag) {
                        modifiers.retain(|&f| f != flag);
                    } else {
                        modifiers.push(flag);
                    }
                    display.prompt(&ask.label(&modifiers, editor.line()))?;
                    continue;
                }
            }
            if opt.no_duplicates && matches!(key, Key::Up | Key::Down) {
                hist_index = if key == Key::Up {
                    hist_index.saturating_sub(1)
                } else {
                    (hist_index + 1).min(history.len())
                };
                editor = Prompt::default();
                if let Some(line) = history.get(hist_index) {
                    editor.edit(Key::Paste(line.clone()));
                }
                display.prompt(&ask.label(&modifiers, editor.line()))?;
                continue;
            }
            if let Some(line) = editor.edit(key) {
                editing = None;
                changed = true;
                match ask {
                    Ask::Examine => {
                        let files = opt.examine(&line);
                        if let Some(path) = files.first() {
                            if let Some(i) = opt.files.iter().position(|f| f == path) {
                                if i == index {
                                    continue;
                                }
                                return Ok(Action::File(i));
                            }
                            match InputFile::examine(path, opt) {
                                Ok(input) => return Ok(Action::Examine(files, input)),
                                Err(e) => {
                                    message = say(open_trouble(path, &e));
                                    filename = true
                                }
                            }
                        }
                        continue;
                    }
                    Ask::Tag if line.is_empty() => continue,
                    // tags replaces the file list only on a successful lookup.
                    Ask::Tag => match opt.tags(&line) {
                        Ok(addresses) => return Ok(Action::Tag(addresses)),
                        Err(e) => {
                            message = say(tag_trouble(&e));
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
                        if opt.incremental {
                            top = search_origin
                        }
                        if line.is_empty() {
                            if let Some(query) = &mut search {
                                query.backwards = mark == b'?'
                            }
                        } else {
                            if opt.no_duplicates {
                                history.retain(|s| *s != line);
                                history.push(line.clone());
                            }
                            match Search::new(&line, mark == b'?', opt, &modifiers) {
                                Ok(query) => search = Some(query),
                                Err(_) => {
                                    message = say("Invalid pattern");
                                    if opt.more {
                                        display.prompt(b"Invalid pattern")?;
                                        message = None;
                                        changed = false;
                                    }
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
                top = search_origin;
                search = if editor.line().is_empty() {
                    None
                } else {
                    Search::new(editor.line(), mark == b'?', opt, &modifiers).ok()
                };
                if search.is_some() {
                    repeat = Some(Repeat {
                        count: 1,
                        reverse: false,
                        across: false,
                    })
                }
            } else {
                display.prompt(&ask.label(&modifiers, editor.line()))?;
                continue;
            }
        } else if let Some(wait) = waiting.take() {
            changed |= !opt.more;
            let n = count(&number);
            if !matches!(wait, Wait::Escape) {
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
                    b'e' if !opt.secure => editing = Some(Ask::Examine),
                    b't' if !opt.secure => editing = Some(Ask::Tag),
                    b'x' if !opt.more && !help && n.max(1) == index + 1 => (),
                    b'x' if !opt.more && n.max(1) <= files => {
                        return Ok(Action::File(n.max(1) - 1))
                    }
                    b'x' if !opt.more => message = say("No such file"),
                    b'd' if !opt.more && !help && files > 1 => return Ok(Action::Remove),
                    b'f' if !opt.more && !help => {
                        message = say(position(opt, &page, index, shift, full, src)?)
                    }
                    _ => display.bell(opt, false)?,
                },
                (Wait::Zed, Key::Byte(b'Z')) => return Ok(Action::Quit),
                (Wait::CtrlX, Key::Byte(24)) => waiting = Some(Wait::Mark(b'\'')),
                (Wait::CtrlX, Key::Byte(22)) if !opt.secure => editing = Some(Ask::Examine),
                (Wait::Mark(cmd), Key::Byte(id)) => {
                    let before = top;
                    match (cmd, id) {
                        (b'm', b'a'..=b'z' | b'A'..=b'Z') => {
                            visit.marks.insert(id, (here.clone(), top.byte, false));
                            marks = visit.marks_in(&here);
                        }
                        (b'M', b'a'..=b'z' | b'A'..=b'Z') => {
                            let at = page.offsets.last().copied().unwrap_or(top.byte);
                            visit.marks.insert(id, (here.clone(), at, true));
                            marks = visit.marks_in(&here);
                        }
                        (b'u', b'a'..=b'z' | b'A'..=b'Z') => {
                            visit.marks.remove(&id);
                            marks = visit.marks_in(&here);
                        }
                        (b'\'', b'\'') => top = last,
                        (b'\'', b'^') => top = Position::at(body),
                        (b'\'', b'$') => {
                            waiting_end = true;
                            last = top;
                        }
                        (b'\'', b'a'..=b'z' | b'A'..=b'Z') => match marks.get(&id) {
                            Some(&(at, true)) => {
                                let end = src.next(at, false)?;
                                top = layout.back(src, Position::at(end), height)?
                            }
                            Some(&(at, false)) => top = Position::at(at),
                            None => {
                                let other = visit.marks.get(&id).and_then(|(file, at, low)| {
                                    let i = opt.files.iter().position(|f| f == file)?;
                                    Some((i, file.clone(), *at, *low))
                                });
                                if let Some((i, file, at, low)) = other {
                                    visit.places.insert(file, Position::at(at));
                                    visit.bottom = low;
                                    return Ok(Action::File(i));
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
                        last = before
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
                        opt.shift.size(width, width.div_ceil(2))
                    };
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
                            shift = layout.widest(src, &page)?.saturating_sub(width);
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
                        Key::Byte(b'u') if search.is_some() => {
                            hidden = !hidden;
                            None
                        }
                        Key::Byte(b'u') => {
                            message = say("No previous regular expression");
                            None
                        }
                        Key::Byte(b'U') => {
                            hidden = true;
                            None
                        }
                        Key::Byte(b'm') => {
                            waiting = Some(Wait::Mark(b'u'));
                            None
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
            if opt.more {
                if let Some(ask) = editing {
                    display.prompt(&ask.label(&modifiers, editor.line()))?
                } else if let Some(notice) = message.take() {
                    display.prompt(&notice)?
                }
            }
            if repeat.is_none() && !adapt {
                continue;
            }
        } else {
            let digit = matches!(key, Key::Byte(b'0'..=b'9'))
                || key == Key::Byte(b'.') && !opt.more && !number.contains(&b'.');
            if let Key::Byte(d) = key {
                if digit {
                    number.push(d);
                    if !opt.more {
                        display.prompt(&[b":", number.as_slice()].concat())?
                    }
                    continue;
                }
            }
            if !number.is_empty() && !opt.more {
                match key {
                    Key::Backspace => {
                        number.pop();
                        changed = true;
                        continue;
                    }
                    Key::Byte(21) => {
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
                _ if opt.more => None,
                Key::Escape => Some(Wait::Escape),
                Key::Byte(b'Z') => Some(Wait::Zed),
                Key::Byte(24) => Some(Wait::CtrlX),
                Key::Byte(cmd @ (b'm' | b'M' | b'\'')) => Some(Wait::Mark(cmd)),
                Key::Byte(b'-') => Some(Wait::Option(Dialog::new(false))),
                Key::Byte(b'_') => Some(Wait::Option(Dialog::new(true))),
                _ => None,
            };
            if let Some(wait) = wait {
                changed |= !opt.more && !matches!(wait, Wait::Escape | Wait::CtrlX);
                waiting = Some(wait);
                continue;
            }
            if let Key::Byte(mark @ (b'/' | b'?')) = key {
                let ask = Ask::Search(mark);
                editing = Some(ask);
                hist_index = history.len();
                search_origin = top;
                modifiers.clone_from(&opt.modifiers);
                display.prompt(&ask.label(&modifiers, editor.line()))?;
                continue;
            }
            let typed = std::mem::take(&mut number);
            // The digits stood where the prompt belongs.
            changed |= !typed.is_empty() && !opt.more;
            let n = count(&typed);
            let default = |v| if n == 0 { v } else { n };
            let key = if !opt.more && n != 0 && key == Key::Byte(b'G') {
                Key::Byte(b'g')
            } else {
                key
            };
            let before = top;
            match key {
                Key::Byte(b'q' | b'Q') => {
                    return Ok(if pending_keys.status == 0 {
                        Action::Quit
                    } else {
                        Action::Status(pending_keys.status)
                    })
                }
                Key::Byte(b'h' | b'H') if !opt.more && !help => {
                    let mut inner = Visit {
                        later: true,
                        ..Visit::default()
                    };
                    let help = &mut Source::text_of(options::HELP.as_bytes(), opt)?;
                    let header = std::mem::take(&mut opt.header);
                    let columns = std::mem::take(&mut opt.columns);
                    let action = view(
                        opt, index, help, &mut inner, None, display, decoder, None, true,
                    )?;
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
                Key::Byte(b'=' | 7) if !opt.more && !help => {
                    message = say(position(opt, &page, index, shift, full, src)?)
                }
                Key::Byte(b'n' | b'N') => {
                    repeat = Some(Repeat {
                        count: if opt.more { 1 } else { default(1) },
                        reverse: key == Key::Byte(b'N'),
                        across: false,
                    })
                }
                Key::Byte(b'g' | b'<') | Key::Home => {
                    let at = src.line(0, n.saturating_sub(1))?;
                    if n > 1 && at >= src.len && src.eof && !opt.more {
                        message = say(format!("Cannot seek to line number {n}"));
                    } else {
                        top = layout.place(src, at)?;
                        if top == before && !opt.more {
                            display.bell(opt, true)?
                        }
                        unread = opt.unread.then_some(at);
                        waiting_end = false;
                        last = before;
                    }
                }
                Key::Byte(b'p' | b'%' | b'P') if !opt.more => {
                    let at = if key == Key::Byte(b'P') {
                        n
                    } else {
                        share(&typed, src.len)
                    };
                    let at = src.prev((at + 1).min(src.len), false)?;
                    top = layout.place(src, at)?;
                    unread = None;
                    if top == before {
                        display.bell(opt, true)?;
                    } else {
                        last = before;
                    }
                }
                Key::Byte(b'G' | b'F' | b'>') | Key::End => {
                    waiting_end = true;
                    following = key == Key::Byte(b'F');
                    unread = None;
                    last = before;
                }
                Key::Right | Key::Left => {
                    if n != 0 {
                        opt.shift = Amount::Fixed(isize::try_from(n).unwrap_or(isize::MAX))
                    }
                    let amount = opt.shift.size(width, width.div_ceil(2));
                    shift = if key == Key::Right {
                        shift.saturating_add(amount)
                    } else {
                        shift.saturating_sub(amount)
                    };
                }
                Key::Byte(b'k' | b'y' | b'u' | 21 | b'b' | 2)
                | Key::PageUp
                | Key::Backspace
                | Key::Up => {
                    top = layout.back(src, top, {
                        let delta = match key {
                            Key::Byte(b'k' | b'y') | Key::Up => default(1),
                            Key::Byte(b'u' | 21) => {
                                if n != 0 && !opt.more {
                                    half = n
                                }
                                default(if half == 0 { height.div_ceil(2) } else { half })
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
                        changed |= !opt.more;
                        continue;
                    }
                    unread = None;
                }
                Key::Byte(b'K' | b'Y' | 11 | 16 | 25 | b'w') if !opt.more => {
                    let delta = if key == Key::Byte(b'w') {
                        default(step)
                    } else {
                        default(1)
                    };
                    top = layout.back(src, top, delta)?;
                    if key == Key::Byte(b'w') && n != 0 {
                        opt.window = isize::try_from(n).unwrap_or(isize::MAX)
                    }
                    if top == before {
                        display.bell(opt, true)?;
                        changed |= !opt.more;
                        continue;
                    }
                    unread = None;
                }
                Key::Byte(b'J') if !opt.more => {
                    top = beyond(&layout, src, top, default(1))?;
                    if top == before {
                        display.bell(opt, true)?;
                        changed |= !opt.more;
                        continue;
                    }
                }
                Key::Byte(b' ' | b'z' | b'f' | b'd' | b'j' | b'e' | b's' | 4 | 5 | 6 | 14 | 22)
                | Key::Down
                | Key::Enter
                | Key::PageDown
                    if if opt.more {
                        !matches!(key, Key::Byte(5 | 14 | 22))
                    } else {
                        key != Key::Byte(b's')
                    } =>
                {
                    if page.end && (opt.more || opt.quit_again && !help) {
                        return Ok(Action::Next);
                    }
                    if key == Key::Byte(b'z') && n != 0 {
                        if opt.more {
                            page_size = Some(n)
                        } else {
                            opt.window = isize::try_from(n).unwrap_or(isize::MAX)
                        }
                    }
                    let lines = match key {
                        Key::Byte(b'j' | b'e' | 5 | 14) | Key::Down | Key::Enter => default(1),
                        Key::Byte(b'd' | 4) => {
                            if n != 0 && !opt.more {
                                half = n
                            }
                            default(if half == 0 { height.div_ceil(2) } else { half })
                        }
                        Key::Byte(b's') if opt.more => height.saturating_add(default(1)),
                        Key::Byte(b'f') if opt.more => {
                            height.saturating_mul(default(1).saturating_add(1))
                        }
                        _ => default(step),
                    };
                    if opt.more && !matches!(key, Key::Byte(b's' | b'f')) {
                        top = page.next;
                        once = Some(lines)
                    } else if !page.end {
                        advance = lines;
                        unread = (opt.unread && (lines >= step || opt.any_unread && lines > 1))
                            .then_some(page.next.byte);
                        if lines > limit(opt.forward_limit) {
                            display.repaint()
                        }
                    } else {
                        display.bell(opt, true)?;
                        changed |= !opt.more;
                        continue;
                    }
                }
                Key::Byte(12) => display.repaint(),
                Key::Byte(b'r' | 18) if !opt.more => display.repaint(),
                Key::Byte(b'R') if !opt.more => {
                    src.reload();
                    display.repaint()
                }
                Key::Byte(b'E') if !opt.more && !opt.secure => editing = Some(Ask::Examine),
                Key::Byte(b'V') if !opt.more => message = say(&opt.version),
                Key::Byte(cmd @ (b't' | b'T')) if !opt.more => {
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
                // Commands of the original that are not here: see less(1).
                Key::Byte(b'!' | b'#' | b'&' | b'+' | b'|' | b's' | b'v') if !opt.more => {
                    message = say("Command not available")
                }
                _ if opt.hint => {
                    display.prompt(b"[Press 'h' for instructions.]")?;
                    continue;
                }
                _ => {
                    display.bell(opt, false)?;
                    changed |= !opt.more;
                    continue;
                }
            }
        }
        if let Some(repeat) = repeat {
            if let Some(mut query) = search.take() {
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
                    marks: &marks,
                    highlight: None,
                };
                let alone = query.across;
                query.across |= repeat.across;
                hidden = false;
                let before = top;
                let mut found = None;
                let mut new_search = new_search;
                for turn in 0..repeat.count {
                    if turn > 0 {
                        page = layout.frame(src, top)?;
                        new_search = false;
                    }
                    let view = search::View {
                        index,
                        top: top.byte,
                        page: &page,
                        layout: &layout,
                        display: &mut *display,
                    };
                    found = query.navigate(src, view, new_search, repeat.reverse, |display| {
                        // Let the normal key loop handle signals and commands such as q.
                        match decoder.read(&mut display.tty, Duration::MAX)? {
                            Input::Key(Key::Enter) => Ok(true),
                            input => {
                                pending_input = Some(input);
                                Ok(false)
                            }
                        }
                    })?;
                    match found {
                        Some((file, pos)) if file == index => {
                            query.hit = Some(pos);
                            if !query.keep || turn + 1 < repeat.count {
                                top = layout.place(src, pos)?;
                            }
                        }
                        _ => break,
                    }
                }
                query.across = alone;
                match found {
                    Some((file, pos)) if file != index => {
                        query.hit = Some(pos);
                        return Ok(Action::Found(file, pos, query));
                    }
                    Some(_) if query.keep => top = before,
                    Some((_, pos)) => {
                        shift = query.visible_shift(src, pos, opt, width, shift)?;
                        last = before;
                    }
                    None => {
                        top = before;
                        if editing.is_none() && pending_input.is_none() {
                            message = say("Pattern not found")
                        }
                    }
                }
                search = Some(query);
            } else {
                message = say("No previous regular expression")
            }
        }
        if adapt {
            src.adapt(opt);
            tabs.clone_from(&opt.tabs);
            if opt.chop {
                top.row = 0
            }
            if let Some(query) = search.take() {
                search = Some(query.renew(opt)?)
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
    ((len as f64 * percent.min(100.0)) / 100.0) as usize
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
    let interactive = bu_sys::isatty(io::stdout().as_fd());
    if interactive {
        if let Some(term) = std::env::var_os("TERM").filter(|_| !opt.dumb) {
            if term
                .to_str()
                .and_then(bu_screen::entry)
                .is_none_or(|e| e.is_dumb())
            {
                let mut err = io::stderr().lock();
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
                writeln!(io::stderr(), "{refused}")?;
                return Ok(1);
            }
        }
        let typed = bu_sys::isatty(io::stdin().as_fd());
        if typed && opt.files.iter().all(|f| f == "-") {
            if opt.more {
                return Err(io::Error::other("supply a file or pipe standard input"));
            }
            writeln!(io::stderr(), "Missing filename (\"less --help\" for help)")?;
            return Ok(0);
        }
    }
    if opt.files.is_empty() {
        opt.files.push("-".into())
    }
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
            let opened = examined.take().map_or_else(
                || {
                    if !opt.more {
                        InputFile::examine(name, &opt)
                    } else {
                        InputFile::open(name, &opt)
                    }
                },
                Ok,
            );
            let mut input = match opened {
                Ok(file) => file,
                Err(e) if interactive && !opt.more => {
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
                    if interactive {
                        status = 1;
                    }
                    i += 1;
                    continue;
                }
            };
            if !interactive {
                let mut out = io::stdout().lock();
                if opt.more && opt.files.len() > 1 {
                    writeln!(out, "::::::::::::::")?;
                    out.write_all(name.as_bytes())?;
                    writeln!(out, "\n::::::::::::::")?;
                }
                if let Err(e) = input.copy(&mut out) {
                    // The preprocessor wrote no data and the file itself would not
                    // open: report it as any other open failure (zstdless `missing`).
                    let Some(input::Fallback(cause)) = e.get_ref().and_then(|x| x.downcast_ref())
                    else {
                        return Err(e);
                    };
                    report_open(mode, interactive, name, cause)?;
                }
                out.flush()?;
                i += 1;
                continue;
            }
            Source::new(input, &opt)?
        };
        src.adapt(&opt);
        shown = Some(i);
        if !opt.more {
            status = 0;
        }
        let action = page_file(&mut opt, i, &mut src, &mut visit, addresses.get(i))?;
        if from_standard {
            standard = Some(src);
        }
        visit.later = true;
        match action {
            Action::Status(code) => return Ok(code),
            Action::Examine(files, input) => {
                // Reuse the successful open, including any LESSOPEN child.
                examined = Some(input);
                i += 1;
                opt.files.splice(i..i, files);
                addresses.clear();
                opt.tag = None;
                visit.later = true;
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
            Action::Signal(sig) => {
                if sig == SIGHUP {
                    bu_sys::process::kill(std::process::id() as i32, sig)?;
                }
                return Ok(sig as u8);
            }
        }
    }
    Ok(status)
}

pub fn run_with_args(mode: Mode, version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    match execute(mode, version, argv) {
        Ok(status) => ExitCode::from(status),
        Err(e) => match e.get_ref().and_then(|e| e.downcast_ref::<options::Usage>()) {
            Some(usage) => {
                let name = mode.name();
                let mut err = io::stderr().lock();
                let _ = write!(err, "{name}: ")
                    .and_then(|_| err.write_all(&told(&usage.text)))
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
