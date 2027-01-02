//! What the commands do, whether a file, a key, a colon, or `-X` asks for them.
use crate::{
    displays::Leave,
    encoding::Encoding,
    format::Place,
    keys::{self, Key, Mapped},
    model::{Action, Context, Display, Flow, Hard, Id, Lock, Session},
    parse,
    prompt::Ask,
    table,
    windows::New,
};
use bu_mux::text;
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    time::Duration,
};

/// Commands for what this screen has only one way of, with the word that asks for that, and what it is.
#[rustfmt::skip]
const FIXED: &[(&str, &str, &str)] = &[
    ("allpartial", "off", "a window is always drawn as a whole"), ("partial", "off", "a window is always drawn as a whole"), ("autonuke", "on", "output that was cleared before it was shown is never sent"),
    ("defautonuke", "on", "output that was cleared before it was shown is never sent"),
    ("c1", "off", "control characters of eight bits are not known"), ("defc1", "off", "control characters of eight bits are not known"), ("charset", "", "character sets come from the program"),
    ("defcharset", "", "character sets come from the program"), ("gr", "off", "the right half of a character set is that of ISO 8859-1"), ("defgr", "off", "the right half of a character set is that of ISO 8859-1"),
    ("cjkwidth", "off", "characters of ambiguous width are narrow"), ("compacthist", "off", "blank lines are kept"), ("console", "off", "the output of the console is not taken over"),
    ("nethack", "off", "messages have their usual words"), ("nonblock", "on", "a display that stands still never keeps a window waiting"), ("defnonblock", "on", "a display that stands still never keeps a window waiting"),
    ("obuflimit", "", "a display has no output that waits for it"), ("defobuflimit", "", "a display has no output that waits for it"), ("pastefont", "off", "fonts of characters are not kept"),
    ("printcmd", "", "nothing is printed from windows"), ("setsid", "on", "each program has a session of its own"), ("su", "", "a display keeps its user"), ("zmodem", "off", "files are sent by programs"),
];

/// Words that `on` and `off` commands say after they did it.
fn says(now: bool, on: &str, off: &str) -> String {
    if now { on } else { off }.to_owned()
}

impl Session {
    /// Tell what a command has to say: to the client that asked, or at the display.
    pub fn say(&mut self, context: &Context, text: &str) {
        self.say_with(context, text, 0);
    }

    fn say_with(&mut self, context: &Context, text: &str, status: u32) {
        if let Some(asker) = context.asker {
            self.answer_visitor(asker, text, status);
        }
        if let Some(id) = context.display {
            self.tell(id, text);
        }
    }

    /// Tell what is wrong with a command.
    pub fn complain(&mut self, context: &Context, text: &str) {
        self.say_with(context, &format!("{}: {text}", context.from), 0);
    }

    /// The same, and whoever asked for it fails.
    fn refuse(&mut self, context: &Context, text: &str) {
        self.say_with(context, &format!("{}: {text}", context.from), 1);
    }

    /// What a setting is now, for the one who typed the command. Files and `-X` set things in silence.
    pub fn note(&mut self, context: &Context, text: &str) {
        if context.from != "-X" {
            self.report(context, text);
        }
    }

    /// What became of a window's log or watch, for `-X` too.
    fn report(&mut self, context: &Context, text: &str) {
        if context.depth == 0 {
            self.say(context, text);
        }
    }

    /// What a variable in a command line stands for, or a capability of the terminal after a colon.
    pub fn variable(&self, context: &Context, name: &str) -> String {
        let display = context.display.and_then(|id| self.displays.get(&id));
        if let Some(name) = name.strip_prefix(':') {
            return display
                .and_then(|display| keys::sent(&display.terminal, name))
                .map(|bytes| text::from_bytes(&bytes))
                .unwrap_or_default();
        }
        match name {
            "TERM" => display.map_or("unknown".to_owned(), |display| display.term.clone()),
            "COLUMNS" => display.map_or(String::new(), |display| display.w.to_string()),
            "LINES" => display.map_or(String::new(), |display| display.h.to_string()),
            "STY" => self.name().to_owned(),
            "PID" => self.pid.to_string(),
            name => self.environment.get(name).cloned().unwrap_or_default(),
        }
    }

    /// Run a line as a file or a colon has it.
    pub fn run_line(&mut self, context: &Context, line: &str) {
        let words = parse::words(line, &|name| self.variable(context, name));
        match words {
            Ok(words) => self.run_words(context, &words),
            Err(message) => self.complain(context, &message),
        }
    }

    /// A command by its name, with what is wrong with it.
    fn action_of(&self, words: &[String]) -> Result<Action, String> {
        let Some((first, rest)) = words.split_first() else {
            return Err("no command".to_owned());
        };
        // A program to run beside that of the window needs no name of a command.
        if first.starts_with(['!', '|', ':'])
            || first.starts_with("exec")
                && first.len() > 4
                && !first.as_bytes()[4].is_ascii_alphanumeric()
        {
            let first = first
                .strip_prefix("exec")
                .or_else(|| first.strip_prefix('!'))
                .unwrap_or(first);
            let mut words = rest.to_vec();
            if !first.is_empty() {
                words.insert(0, first.to_owned());
            }
            return Ok(Action {
                name: "exec",
                words,
            });
        }
        let &(name, counts, _) =
            table::find(first).ok_or_else(|| format!("unknown command '{first}'"))?;
        if let Some(wrong) = table::wrong_count(counts, rest.len()) {
            return Err(format!("{name}: {wrong}"));
        }
        Ok(Action {
            name,
            words: rest.to_vec(),
        })
    }

    pub fn run_words(&mut self, context: &Context, words: &[String]) {
        let Some(first) = words.first() else { return };
        // That it cannot be asked counts for more than what is wrong with its words.
        if let Some((name, ..)) = table::find(first)
            .filter(|(.., needs)| context.asker.is_some() && needs & table::ASKED == 0)
        {
            return self.say_with(context, &format!("{name} command cannot be queried."), 1);
        }
        match self.action_of(words) {
            Ok(action) => self.act(context, &action),
            Err(message) => self.complain(context, &message),
        }
    }

    /// Run the lines that are left of files, until one of them sleeps.
    pub fn run_lines(&mut self, mut lines: VecDeque<(Context, String)>) {
        while let Some((context, line)) = lines.pop_front() {
            let shown = |session: &Self| {
                context
                    .display
                    .and_then(|id| session.displays.get(&id))
                    .and_then(|display| display.window())
            };
            let before = shown(self);
            let picked = self.picked.take();
            self.run_line(&context, &line);
            // The lines after one that makes or chooses a window are for that window.
            let after = shown(self);
            if after != before {
                self.picked = Some(after);
            }
            // A window that is gone leaves none.
            else if context.display.is_none()
                && self.picked.is_none()
                && context
                    .window
                    .is_some_and(|id| !self.windows.contains_key(&id))
            {
                self.picked = Some(None);
            }
            match self.picked {
                Some(window) => {
                    for (context, _) in &mut lines {
                        context.window = window;
                    }
                }
                None => self.picked = picked,
            }
            if let Some((_, more)) = &mut self.asleep {
                more.extend(lines);
                return;
            }
        }
    }

    /// The commands of a file. Its name is what complaints begin with.
    fn source(&mut self, context: &Context, path: &Path) -> std::io::Result<()> {
        let bytes = bu_mux::files::read_now(path)?;
        let from = text::from_bytes(std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str()));
        let context = Context {
            from,
            depth: context.depth + 1,
            ..context.clone()
        };
        let whole = text::from_bytes(&bytes);
        let lines = whole
            .lines()
            .map(|line| (context.clone(), line.to_owned()))
            .collect();
        self.run_lines(lines);
        Ok(())
    }

    /// Read the configuration of the system and that of the user.
    pub fn read_config(&mut self, context: &Context) {
        let get = |session: &Self, name: &str| {
            session
                .environment
                .get(name)
                .filter(|value| !value.is_empty())
                .cloned()
        };
        let system = get(self, "SYSSCREENRC").unwrap_or_else(|| "/etc/screenrc".to_owned());
        let own = self
            .start
            .config
            .clone()
            .or_else(|| get(self, "SCREENRC"))
            .or_else(|| get(self, "HOME").map(|home| format!("{home}/.screenrc")));
        let mut lines: VecDeque<(Context, String)> = VecDeque::new();
        for path in [Some(system), own].into_iter().flatten() {
            // Each of them is a line, so that a `sleep` in the first one comes before the second one.
            lines.push_back((
                Context {
                    depth: 1,
                    ..context.clone()
                },
                path,
            ));
        }
        while let Some((context, path)) = lines.pop_front() {
            let _ = self.source(
                &Context {
                    depth: 0,
                    ..context
                },
                Path::new(&bu_sys::os_string(text::to_bytes(&path))),
            );
            if let Some((_, more)) = &mut self.asleep {
                more.extend(
                    lines
                        .into_iter()
                        .map(|(context, path)| (context, format!("source \"{path}\""))),
                );
                return;
            }
        }
    }

    /// Whether the user of a command can type in its window, and says so if not.
    pub fn may_write(&mut self, context: &Context) -> bool {
        if self.may_type(context.user, context.window) {
            return true;
        }
        let (number, name) = (
            self.window(context.window)
                .map_or(0, |window| window.number),
            self.users[context.user].name.clone(),
        );
        self.refuse(
            context,
            &format!("window {number}: write permission denied (user {name})"),
        );
        false
    }

    /// Whether someone may not see a window, and hears of that.
    pub fn is_hidden_from(&mut self, context: &Context, id: Id) -> bool {
        let Some(window) = self
            .windows
            .get(&id)
            .filter(|window| !self.may_see(context.user, window))
        else {
            return false;
        };
        let text = format!(
            "window {}: read permission denied (user {})",
            window.number, self.users[context.user].name
        );
        self.refuse(context, &text);
        true
    }

    /// Run a command, after a look at whether it can be run now.
    pub fn run(&mut self, context: &Context, name: &str, words: &[String]) {
        let Some(&(name, counts, needs)) = table::find(name) else {
            return;
        };
        if let Some(wrong) = table::wrong_count(counts, words.len()) {
            return self.complain(context, &format!("{name}: {wrong}"));
        }
        if !self.may_run(context.user, name) {
            let user = self.users[context.user].name.clone();
            return self.refuse(context, &format!("{name}: permission denied (user {user})"));
        }
        let display = context
            .display
            .filter(|id| self.displays.get(id).is_some_and(|display| !display.ending));
        let window = context.window.filter(|id| self.windows.contains_key(id));
        if needs & table::DISPLAY != 0 && display.is_none() {
            return self.refuse(context, &format!("{name}: display required"));
        }
        if let Some(region) = display
            .filter(|_| name == "info" && window.is_none())
            .and_then(|id| self.displays.get(&id))
            .map(Display::region)
        {
            let text = format!("(1,1)/({},{}) no window", region.w, region.h);
            return self.say(context, &text);
        }
        // The second word is for the terminal, which is there before the first window.
        let is_for_terminal =
            display.is_some() && words.len() == 2 && matches!(name, "encoding" | "kanji");
        if needs & table::WINDOW != 0 && window.is_none() && !is_for_terminal {
            return self.refuse(context, &format!("{name}: window required"));
        }
        let context = &Context {
            display,
            window,
            ..context.clone()
        };
        if let Some((_, only, why)) = FIXED.iter().find(|(fixed, ..)| *fixed == name) {
            let fits = words.first().is_some_and(|word| {
                word == only || name.ends_with("nonblock") && parse::number(word).is_some()
            });
            return if fits {
            } else if words.is_empty() {
                self.say(context, &format!("{name}: {why}"))
            } else {
                self.refuse(context, &format!("{name}: {why}"))
            };
        }
        if let Some(id) = window {
            if self.run_window(context, id, name, words) {
                return;
            }
        }
        if let Some(id) = display {
            if self.run_display(context, id, name, words) {
                return;
            }
        }
        if self.run_setting(context, name, words) {
            return;
        }
        self.run_other(context, name, words);
    }

    /// `on` and `off`, or the other of the two without a word.
    fn switched(
        &mut self,
        context: &Context,
        name: &str,
        word: Option<&String>,
        now: bool,
    ) -> Option<bool> {
        let Some(word) = word else { return Some(!now) };
        let found = parse::switch(word);
        if found.is_none() {
            self.complain(
                context,
                &format!("{name}: invalid argument. Give 'on' or 'off'"),
            );
        }
        found
    }

    fn numeric(&mut self, context: &Context, name: &str, word: &str) -> Option<u32> {
        let found = parse::number(word);
        if found.is_none() {
            self.complain(
                context,
                &format!("{name}: invalid argument. Give numeric argument."),
            );
        }
        found
    }

    fn seconds(&mut self, context: &Context, name: &str, word: &str) -> Option<Duration> {
        let found = word
            .parse::<f64>()
            .ok()
            .filter(|_| word.starts_with(|c: char| c.is_ascii_digit() || c == '.'))
            .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
            .filter(|wait| wait.as_secs() < 1 << 30);
        if found.is_none() {
            self.complain(
                context,
                &format!("{name}: invalid argument. Give floating point argument."),
            );
        }
        found
    }

    fn encoding_named(&mut self, context: &Context, command: &str, name: &str) -> Option<Encoding> {
        let found = Encoding::named(name);
        if found.is_none() {
            self.say(context, &format!("{command}: unknown encoding '{name}'"));
        }
        found
    }

    /// Give a display the encoding of a word: a name, or whether it is UTF-8.
    fn recode_named(&mut self, context: &Context, display: Id, name: &str, word: &String) {
        let encoding = if name == "utf8" {
            self.switched(context, name, Some(word), false).map(|on| {
                if on {
                    Encoding::UTF8
                } else {
                    Encoding::LATIN1
                }
            })
        } else {
            self.encoding_named(context, name, word)
        };
        if let Some(encoding) = encoding {
            self.recode_display(display, encoding);
        }
    }

    /// Commands for a window. The answer is whether it was one.
    fn run_window(&mut self, context: &Context, id: Id, name: &str, words: &[String]) -> bool {
        let word = words.first();
        let on = |now: bool, name: &str| format!("{}{name}", if now { "+" } else { "-" });
        macro_rules! window {
            () => {
                match self.windows.get_mut(&id) {
                    Some(window) => window,
                    None => return true,
                }
            };
        }
        macro_rules! switch {
            ($now:expr) => {{
                let now = $now;
                match self.switched(context, name, word, now) {
                    Some(on) => on,
                    None => return true,
                }
            }};
        }
        match name {
            "bce" => {
                let now = switch!(window!().bce);
                window!().bce = now;
                window!().vt.erase_with_color(now);
                self.note(
                    context,
                    &says(
                        now,
                        "Will erase with background color",
                        "Will not erase with background color",
                    ),
                );
            }
            "break" | "pow_break" => {
                // The terminal of a program has no line, and nothing comes of a break there.
                let count = match word {
                    Some(word) => {
                        let Some(count) = self.numeric(context, name, word) else {
                            return true;
                        };
                        Some(count)
                    }
                    None => None,
                };
                self.send_break(id, count, name == "pow_break");
            }
            "bumpleft" | "bumpright" => {
                let number = window!().number;
                let all = self.in_order();
                let at = all
                    .iter()
                    .position(|window| window.number == number)
                    .unwrap_or(0);
                let other = if name == "bumpleft" {
                    at.checked_sub(1)
                } else {
                    Some(at + 1)
                }
                .and_then(|at| all.get(at))
                .map(|window| window.id);
                match other {
                    Some(other) => self.swap_numbers(id, other),
                    None => self.say(context, "Given window position is invalid."),
                }
            }
            "clear" => {
                let window = window!();
                window.clear();
                self.redraw_window(id);
            }
            "dumptermcap" => {
                let window = window!();
                let (term, size) = (
                    window
                        .environment
                        .iter()
                        .find(|(name, _)| name == "TERM")
                        .map_or("screen".to_owned(), |(_, term)| term.clone()),
                    window.vt.size(),
                );
                let outside = context
                    .display
                    .and_then(|id| self.displays.get(&id))
                    .map(|display| display.term.clone())
                    .unwrap_or_default();
                let (names, parts) = self.termcap(&term, &outside, size);
                let path = self.socket.with_file_name(".termcap");
                let shown =
                    text::from_bytes(std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str()));
                let message = match crate::buffers::write_file(
                    &path,
                    false,
                    true,
                    crate::windows::termcap_file(&names, &parts).as_bytes(),
                ) {
                    Ok(()) => format!("Termcap entry written to \"{shown}\"."),
                    Err(_) => format!("Cannot open \"{shown}\""),
                };
                self.say(context, &message);
            }
            "dynamictitle" => window!().dynamic_title = switch!(true),
            "encoding" | "kanji" => {
                if let Some(encoding) = self.encoding_named(context, name, &words[0]) {
                    window!().encoding = encoding;
                    if let Some((display, word)) = context.display.zip(words.get(1)) {
                        self.recode_named(context, display, name, word);
                    }
                }
            }
            "utf8" => {
                let now = switch!(window!().encoding == Encoding::UTF8);
                let of = |on: bool| if on { Encoding::UTF8 } else { Encoding::LATIN1 };
                window!().encoding = of(now);
                if let Some((display, word)) = context.display.zip(words.get(1)) {
                    self.recode_named(context, display, name, word);
                }
                self.note(
                    context,
                    &says(
                        now,
                        "Will use UTF-8 encoding",
                        "Will not use UTF-8 encoding",
                    ),
                );
            }
            "exec" => self.exec(context, words),
            "flow" => {
                let flow = match word.map(String::as_str) {
                    None => match window!().flow {
                        Flow::Auto => Flow::On,
                        Flow::On => Flow::Off,
                        Flow::Off => Flow::Auto,
                    },
                    Some("auto") => Flow::Auto,
                    Some(_) => {
                        if switch!(false) {
                            Flow::On
                        } else {
                            Flow::Off
                        }
                    }
                };
                window!().flow = flow;
                for display in self.displays.values_mut().filter(|display| display.held) {
                    (display.held, display.dirty) = (false, true);
                }
                let message = match flow {
                    Flow::On => "+flow".to_owned(),
                    Flow::Off => "-flow".to_owned(),
                    Flow::Auto => format!("{}(auto)", on(window!().stops(), "flow")),
                };
                self.note(context, &message);
            }
            "group" => match word.map(String::as_str) {
                None => {
                    let group = self.group_text(id);
                    self.say(context, &group);
                }
                Some("none") => {
                    window!().group = None;
                    self.redraw_all();
                }
                Some(name) => {
                    let group = self.window_named(name).filter(|group| {
                        self.windows
                            .get(group)
                            .is_some_and(|window| window.is_group)
                    });
                    // No group is within itself.
                    let mut at = group;
                    while let Some(outer) = at {
                        if outer == id {
                            break;
                        }
                        at = self.windows.get(&outer).and_then(|window| window.group);
                    }
                    if group.is_some() && at.is_none() {
                        window!().group = group;
                        self.redraw_all();
                    } else {
                        let group = self.group_text(id);
                        self.say(context, &group);
                    }
                }
            },
            "hardcopy" => self.hard_copy(context, words),
            "width" | "height" => self.set_size(context, id, name, words),
            "history" => {
                if context
                    .display
                    .and_then(|id| self.displays.get(&id))
                    .is_some_and(|display| !display.region().over.is_empty())
                {
                    self.say(context, "Must be on a window layer")
                } else if self.may_write(context) {
                    if let Some(display) = context.display {
                        if !self.recall_command(display) {
                            self.tell(display, "empty buffer");
                        }
                    }
                }
            }
            "hstatus" => {
                window!().hstatus = words[0].clone();
                self.redraw_all();
            }
            "info" => {
                let info = self.info(context, id);
                self.say(context, &info);
            }
            "kill" => self.kill(context, id),
            "log" => {
                let wants = match word {
                    None => window!().log.is_none(),
                    Some(word) => match parse::switch(word) {
                        Some(on) => on,
                        None => {
                            let logs = window!().log.is_some();
                            self.say(
                                context,
                                if logs {
                                    "You are already logging."
                                } else {
                                    "You are not logging."
                                },
                            );
                            return true;
                        }
                    },
                };
                if wants {
                    if self.is_hidden_from(context, id) {
                        return true;
                    }
                    match self.start_log(id) {
                        Some(Ok(message)) => self.report(context, &message),
                        Some(Err(message)) => self.say(context, &message),
                        None => self.report(context, "You are already logging."),
                    }
                } else {
                    let name = window!().log.as_ref().map(|log| log.name.clone());
                    if self.close_log(id) {
                        self.report(
                            context,
                            &format!("Logfile \"{}\" closed.", name.unwrap_or_default()),
                        );
                        self.redraw_all();
                    } else {
                        self.report(context, "You are not logging.");
                    }
                }
            }
            "meta" => {
                let key = self.users[context.user].escape.0;
                if self.may_write(context) {
                    self.write_window(id, &[key]);
                }
            }
            "xon" | "xoff" => {
                if self.may_write(context) {
                    self.write_window(id, if name == "xon" { b"\x11" } else { b"\x13" });
                }
            }
            "monitor" => {
                let now = switch!(window!().monitor);
                let window = window!();
                (window.monitor, window.active) = (now, false);
                let number = window.number;
                let which = format!("Window {number} ({})", self.title_of(context, id));
                self.report(
                    context,
                    &if now {
                        format!("{which} is now being monitored for all activity.")
                    } else {
                        format!("{which} is no longer being monitored for activity.")
                    },
                );
            }
            "silence" => {
                let usual = self.settings.silencewait;
                let seconds = match word {
                    None => window!().silence.is_none().then_some(usual),
                    Some(word) => match parse::number(word) {
                        Some(0) => None,
                        Some(seconds) => Some(seconds),
                        None => switch!(false).then_some(usual),
                    },
                };
                let window = window!();
                (window.silence, window.silent, window.quiet, window.heard) =
                    (seconds, false, 0, std::time::Instant::now());
                self.watch_silence(id);
                self.note(
                    context,
                    &seconds.map_or(
                        "The window is no longer being monitored for silence.".to_owned(),
                        |seconds| {
                            format!("The window is now being monitored for {seconds} sec. silence.")
                        },
                    ),
                );
            }
            "number" => self.set_number(context, id, word),
            "reset" => {
                let window = window!();
                let wrap = self.settings.new.wrap;
                window.vt.feed(b"\x1bc");
                window.history.drain(&mut window.vt);
                window.vt.set_autowrap(wrap);
                self.redraw_window(id);
                if context.display.is_some() {
                    return false;
                }
            }
            "scrollback" => {
                if let Some(lines) = self.numeric(context, name, &words[0]) {
                    let window = window!();
                    window.history.set_limit((lines as usize).min(1 << 24));
                    self.note(context, &format!("scrollback set to {lines}"));
                }
            }
            "slowpaste" => {
                let mut now = "is unset".to_owned();
                if let Some(word) = word {
                    let Some(wait) = self.numeric(context, name, word) else {
                        return true;
                    };
                    window!().slowpaste = wait.into();
                    now = if wait > 0 {
                        format!("set to {wait} milliseconds")
                    } else {
                        "now unset".to_owned()
                    };
                } else if window!().slowpaste > 0 {
                    now = format!("is {} milliseconds", window!().slowpaste);
                }
                let number = window!().number;
                self.note(context, &format!("Slowpaste in window {number} {now}."));
            }
            "stuff" => {
                let text = match words {
                    [] => {
                        if let Some(display) = context.display {
                            self.ask(
                                display,
                                "Stuff:",
                                Ask::Word(Action {
                                    name: "stuff",
                                    words: Vec::new(),
                                }),
                                "",
                            );
                        }
                        return true;
                    }
                    [option, key] if option == "-k" => {
                        let Some(display) = context.display.and_then(|id| self.displays.get(&id))
                        else {
                            self.refuse(context, "stuff: display required");
                            return true;
                        };
                        match keys::sent(&display.terminal, key) {
                            Some(bytes) => bytes,
                            None => {
                                self.complain(context, &format!("stuff: unknown key '{key}'"));
                                return true;
                            }
                        }
                    }
                    [text] => text::to_bytes(text),
                    _ => {
                        self.complain(context, "stuff: invalid option");
                        return true;
                    }
                };
                // For someone at a display it is as if they had typed it, and scripts reach the program.
                match context.display.filter(|display| {
                    context.from.is_empty()
                        && self
                            .displays
                            .get(display)
                            .is_some_and(|display| display.window() == Some(id))
                }) {
                    Some(display) => self.feed(display, &text),
                    None => {
                        if self.may_write(context) {
                            self.write_window(id, &text);
                        }
                    }
                }
            }
            "title" => match word {
                None if context.asker.is_some() => {
                    let title = self.title_of(context, id).to_owned();
                    self.say(context, &title);
                }
                None => {
                    let title = self.title_of(context, id).to_owned();
                    if let Some(display) = context.display {
                        self.ask(
                            display,
                            "Set window's title to: ",
                            Ask::Word(Action {
                                name: "title",
                                words: Vec::new(),
                            }),
                            &title,
                        );
                    }
                }
                Some(title) => {
                    let window = window!();
                    window.title = crate::windows::without_controls(title);
                    window.given_title.clone_from(&window.title);
                    self.redraw_all();
                }
            },
            "wrap" => {
                let now = switch!(window!().vt.autowrap());
                window!().vt.set_autowrap(now);
                self.note(context, &on(now, "wrap"));
            }
            "writelock" => {
                let lock = match word.map(String::as_str) {
                    None => window!().lock,
                    Some("auto") => Lock::Auto,
                    Some(_) => {
                        if switch!(false) {
                            Lock::On
                        } else {
                            Lock::Off
                        }
                    }
                };
                if word.is_some() {
                    let user = context.user;
                    if window!().writer.is_some_and(|writer| writer != user) && user != 0 {
                        self.may_write(context);
                        return true;
                    }
                    let window = window!();
                    (window.lock, window.writer) = (lock, (lock != Lock::Off).then_some(user));
                }
                self.report(
                    context,
                    &format!(
                        "writelock {}",
                        match lock {
                            Lock::On => "on",
                            Lock::Off => "off",
                            Lock::Auto => "auto",
                        }
                    ),
                );
            }
            "copy" => {
                if let Some(display) = context.display {
                    if !self.enter_copy(display) {
                        self.tell(display, "Must be on a window layer");
                    }
                }
            }
            "fit" => {
                if let Some(region) = context
                    .display
                    .and_then(|id| self.displays.get(&id))
                    .map(|display| display.region())
                {
                    let (w, h) = (region.w, region.h);
                    self.resize_window(id, w, h);
                }
            }
            _ => return false,
        }
        true
    }

    fn group_text(&self, id: Id) -> String {
        self.windows
            .get(&id)
            .and_then(|window| self.window(window.group))
            .map_or("window belongs to no group".to_owned(), |group| {
                format!("window group is {} ({})", group.number, group.title)
            })
    }

    fn set_number(&mut self, context: &Context, id: Id, word: Option<&String>) {
        let Some((own, title)) = self
            .windows
            .get(&id)
            .map(|window| (window.number, self.title_of(context, id).to_owned()))
        else {
            return;
        };
        let Some(word) = word else {
            // A script that asks for the number wants nothing but that.
            return self.say(
                context,
                &format!(
                    "{}{own} ({title}){}",
                    if context.asker.is_some() {
                        ""
                    } else {
                        "This is window "
                    },
                    if context.asker.is_some() { "" } else { "." }
                ),
            );
        };
        let (sign, digits) = match word.strip_prefix('+') {
            Some(rest) => (1, rest),
            None => match word.strip_prefix('-') {
                Some(rest) => (-1, rest),
                None => (0, word.as_str()),
            },
        };
        let Some(number) = self.numeric(context, "number", digits) else {
            return;
        };
        let number = match sign {
            0 => Some(number),
            1 => own.checked_add(number),
            _ => own.checked_sub(number),
        }
        .filter(|&number| number < self.settings.maxwin);
        let Some(number) = number else {
            return self.say_with(context, "Given window position is invalid.", 1);
        };
        if let Some(other) = self.numbered(number).map(|window| window.id) {
            if other != id {
                self.swap_numbers(id, other);
            }
        } else if let Some(window) = self.windows.get_mut(&id) {
            window.number = number;
            self.redraw_all();
        }
    }

    fn set_size(&mut self, context: &Context, id: Id, name: &str, words: &[String]) {
        let (only_window, words) = match words {
            [first, rest @ ..] if first == "-w" || first == "-d" => (first == "-w", rest),
            words => (false, words),
        };
        let (w, h) = self
            .windows
            .get(&id)
            .map_or((80, 24), |window| window.vt.size());
        let mut numbers = Vec::new();
        for word in words {
            match self.numeric(context, name, word) {
                Some(number) => numbers.push((number as usize).clamp(1, 10_000)),
                None => return,
            }
        }
        if numbers.len() > 2 {
            return self.complain(context, &format!("{name}: two numbers at most"));
        }
        let wide = name == "width";
        let first = numbers.first().copied().unwrap_or_else(|| {
            if wide {
                if w == 80 {
                    132
                } else {
                    80
                }
            } else if h == 24 {
                42
            } else {
                24
            }
        });
        let second = numbers.get(1).copied();
        let size = if wide {
            (first, second.unwrap_or(h))
        } else {
            (second.unwrap_or(w), first)
        };
        if only_window || context.display.is_none() {
            return self.resize_window(id, size.0, size.1);
        }
        self.say(
            context,
            &format!(
                "Your termcap does not specify how to change the terminal's {name} to {first}."
            ),
        );
    }

    /// What `info` says about a window.
    fn info(&self, context: &Context, id: Id) -> String {
        let Some(window) = self.windows.get(&id) else {
            return String::new();
        };
        let ((x, y), (w, h)) = (window.vt.cursor(), window.vt.size());
        let sign = |on: bool| if on { '+' } else { '-' };
        let auto = window.stops();
        let flow = match window.flow {
            Flow::Auto => format!("{}flow", sign(auto)),
            Flow::On => format!("+({})flow", sign(auto)),
            Flow::Off => format!("-({})flow", sign(auto)),
        };
        let mut out = format!(
            "({},{})/({w},{h})+{} {flow}",
            x + 1 + usize::from(window.vt.row_is_full()),
            y + 1,
            window.history.limit
        );
        for (is, name) in [
            (!window.vt.autowrap(), "-wrap"),
            (window.vt.insert_mode(), "ins"),
            (window.vt.origin_mode(), "org"),
            (window.vt.keypad_mode(), "app"),
            (window.log.is_some(), "log"),
            (window.monitor, "mon"),
        ] {
            if is {
                out.push(' ');
                out.push_str(name);
            }
        }
        let encoding = window.encoding.name();
        if !encoding.is_empty() {
            out.push(' ');
            out.push_str(encoding);
        }
        if let Some(modem) = window.modem() {
            out.push(' ');
            out.push_str(&modem);
        }
        format!("{out} {}({})", window.number, self.title_of(context, id))
    }

    fn kill(&mut self, context: &Context, id: Id) {
        let filter = self
            .windows
            .get(&id)
            .is_some_and(|window| window.exec.is_some());
        if let Some(display) = context
            .display
            .filter(|_| context.from.is_empty() && !context.sure)
        {
            return self.ask(
                display,
                if filter {
                    "Really kill this filter [y/n]"
                } else {
                    "Really kill this window [y/n]"
                },
                Ask::Sure(
                    Action {
                        name: "kill",
                        words: Vec::new(),
                    },
                    Some(id),
                ),
                "",
            );
        }
        if self
            .windows
            .get(&id)
            .is_some_and(|window| window.exec.is_some())
        {
            self.close_exec(id);
            return self.say(context, "Filter removed.");
        }
        if !self.may_write(context) {
            return;
        }
        let killed = self.windows.get(&id).map(|window| {
            format!(
                "Window {} ({}) killed.",
                window.number,
                self.title_of(context, id)
            )
        });
        self.close_window(id);
        if let Some((display, killed)) = context.display.zip(killed) {
            self.tell(display, &killed);
        }
    }

    /// Commands for a display. The answer is whether it was one.
    fn run_display(&mut self, context: &Context, id: Id, name: &str, words: &[String]) -> bool {
        let word = words.first();
        macro_rules! display {
            () => {
                match self.displays.get_mut(&id) {
                    Some(display) => display,
                    None => return true,
                }
            };
        }
        match name {
            "blanker" => self.blank(id),
            "encoding" | "kanji" => {
                if let Some(word) = words.get(1) {
                    self.recode_named(context, id, name, word);
                }
            }
            "colon" => self.ask(id, ":", Ask::Command, word.map_or("", String::as_str)),
            "command" => {
                let class = match words {
                    [] => String::new(),
                    [option, class] if option == "-c" => class.clone(),
                    _ => {
                        self.complain(context, "command: no or two arguments required");
                        return true;
                    }
                };
                if !class.is_empty() && !self.binds.contains_key(&class) {
                    self.say(context, &format!("Unknown command class '{class}'"));
                    return true;
                }
                display!().keys.class = Some(class);
            }
            "copy" => self.tell(id, "copy: window required"),
            "detach" => self.detach(
                id,
                if word.is_some_and(|word| word == "-h") {
                    Leave::HungUp
                } else {
                    Leave::Detached
                },
            ),
            "pow_detach" => self.detach(id, Leave::Power),
            "digraph" => match words {
                [] => self.ask(id, "Enter digraph: ", Ask::Digraph, ""),
                [typed] => {
                    let typed = typed.clone();
                    // The first of two characters can wait for the second one.
                    if typed.chars().count() == 1 {
                        self.ask(id, "Enter digraph: ", Ask::Digraph, &typed);
                    } else {
                        self.enter_digraph(id, &typed);
                    }
                }
                [pair, value, ..] => {
                    let mut chars = pair.chars();
                    let (Some(a), Some(b), None) = (chars.next(), chars.next(), chars.next())
                    else {
                        self.complain(context, "digraph: two characters expected");
                        return true;
                    };
                    let hexadecimal = value
                        .strip_prefix("U+")
                        .or_else(|| value.strip_prefix("0x"));
                    let number = hexadecimal.map_or_else(
                        || parse::number(value),
                        |digits| u32::from_str_radix(digits, 16).ok(),
                    );
                    match number {
                        Some(0) => {
                            self.digraphs.remove(&(a, b));
                        }
                        number => match number.and_then(char::from_u32) {
                            Some(c) => {
                                self.digraphs.insert((a, b), c);
                            }
                            None => self.complain(
                                context,
                                "digraph: invalid argument. Give numeric argument.",
                            ),
                        },
                    }
                }
            },
            "dinfo" => {
                let text = {
                    let display = display!();
                    format!(
                        "({},{}){} {} {}",
                        display.w,
                        display.h,
                        Some(display.encoding.name())
                            .filter(|name| !name.is_empty())
                            .map_or(String::new(), |name| format!(" {name}")),
                        display.term.split('-').next().unwrap_or_default(),
                        if display.colors() > 8 {
                            "color iso2022"
                        } else {
                            "iso2022"
                        }
                    )
                };
                self.tell(id, &text);
            }
            "displays" => self.show_displays(id),
            "focus" => self.move_focus(context, id, word.map_or("next", String::as_str)),
            "help" => match words {
                [] => self.show_help(id, ""),
                [option, class] if option == "-c" => {
                    if self.binds.contains_key(class) {
                        self.show_help(id, class);
                    } else {
                        self.say(context, &format!("Unknown command class '{class}'"));
                    }
                }
                _ => self.complain(context, "help: -c and a class expected"),
            },
            "lastmsg" => {
                let text = display!().last_message.clone();
                if context.asker.is_some() || !text.is_empty() {
                    self.say(context, &text);
                }
            }
            "license" => self.show_notice(id),
            "lockscreen" => self.lend_back(id, true),
            "suspend" => self.lend_back(id, false),
            "mapdefault" => self.skip_maps(id, false),
            "mapnotnext" => self.skip_maps(id, true),
            "mousetrack" => {
                if let Some(word) = word {
                    let Some(now) = self.switched(context, name, Some(word), false) else {
                        return true;
                    };
                    let display = display!();
                    (display.mouse, display.dirty) = (now, true);
                } else {
                    let text = format!(
                        "Mouse tracking for this display is turned {}",
                        if display!().mouse { "on" } else { "off" }
                    );
                    self.tell(id, &text);
                }
            }
            "only" => self.close_region(id, true),
            "remove" => self.close_region(id, false),
            "split" => self.split(context, id, words),
            "resize" => self.resize(context, id, words),
            "process" => match word {
                None => self.ask(
                    id,
                    "Process register:",
                    Ask::Key(Action {
                        name: "process",
                        words: Vec::new(),
                    }),
                    "",
                ),
                Some(word) => {
                    let Some(key) = parse::one_key(word) else {
                        self.complain(
                            context,
                            "process: character, ^x, or (octal) \\032 expected.",
                        );
                        return true;
                    };
                    let bytes = self.registers.get(&key).cloned().unwrap_or_default();
                    if bytes.is_empty() {
                        self.say(context, "Empty register.");
                        return true;
                    }
                    // A register could name itself.
                    if self.nested >= 10 {
                        return true;
                    }
                    self.nested += 1;
                    self.typed(id, &bytes);
                    self.nested -= 1;
                }
            },
            "redisplay" | "reset" => {
                display!().shown = None;
                self.refit(id);
            }
            "windowlist" => match word.map(String::as_str) {
                Some("string") => {
                    if let Some(string) = words.get(1) {
                        self.settings.list_string.clone_from(string);
                    }
                    let text = format!("windowlist string is '{}'", self.settings.list_string);
                    self.note(context, &text);
                }
                Some("title") => {
                    if let Some(title) = words.get(1) {
                        self.settings.list_title.clone_from(title);
                    }
                    let text = format!("windowlist title is '{}'", self.settings.list_title);
                    self.note(context, &text);
                }
                _ if words.iter().all(|word| {
                    word.starts_with('-')
                        && word.len() > 1
                        && word[1..].chars().all(|c| "bgm".contains(c))
                }) =>
                {
                    let has = |letter| words.iter().any(|word| word.contains(letter));
                    self.show_windows(id, has('b'), has('m'), has('g'));
                }
                _ => self.say(
                    context,
                    "usage: windowlist [-b] [-g] [-m] [string [string] | title [title]]",
                ),
            },
            _ => return false,
        }
        true
    }

    /// Commands that change a setting. The answer is whether it was one.
    fn run_setting(&mut self, context: &Context, name: &str, words: &[String]) -> bool {
        let word = words.first();
        // Settings that are on or off, and what is said afterward.
        macro_rules! switch {
            ($place:expr, $on:expr, $off:expr) => {{
                let now = $place;
                if let Some(now) = self.switched(context, name, word, now) {
                    $place = now;
                    let text = says(now, $on, $off);
                    if !text.is_empty() {
                        self.note(context, &text);
                    }
                }
            }};
            ($place:expr) => {
                switch!($place, "", "")
            };
        }
        macro_rules! string {
            ($place:expr, $label:expr) => {{
                if let Some(word) = word {
                    $place = word.clone();
                } else {
                    let text = format!("{} is '{}'", $label, $place);
                    self.say(context, &text);
                }
            }};
        }
        match name {
            "activity" => self.settings.activity = words[0].clone(),
            "altscreen" => {
                let Some(on) = self.switched(context, name, word, self.settings.altscreen) else {
                    return true;
                };
                self.settings.altscreen = on;
                for window in self.windows.values_mut() {
                    window.vt.allow(on, true);
                }
                let text = says(
                    self.settings.altscreen,
                    "Will do alternate screen switching",
                    "Will not do alternate screen switching",
                );
                self.note(context, &text);
            }
            "attrcolor" => {
                let mut chars = words[0].chars();
                let (Some(letter), None) = (chars.next(), chars.next()) else {
                    self.complain(context, "attrcolor: one letter of an attribute expected");
                    return true;
                };
                match words.get(1) {
                    Some(change)
                        if crate::format::restyle(Default::default(), change).is_none() =>
                    {
                        self.complain(context, &format!("attrcolor: '{change}' is no color"))
                    }
                    Some(change) => {
                        self.settings
                            .attribute_colors
                            .insert(letter, change.clone());
                    }
                    None => {
                        self.settings.attribute_colors.remove(&letter);
                    }
                }
                self.redraw_all();
            }
            "autodetach" => switch!(self.settings.autodetach),
            "bell_msg" => string!(self.settings.bell_msg, "bell_msg"),
            "vbell_msg" => string!(self.settings.vbell_msg, "vbell_msg"),
            "pow_detach_msg" => string!(self.settings.detach_message, "pow_detach_msg"),
            "bufferfile" => {
                self.settings.buffer_file = word
                    .cloned()
                    .unwrap_or_else(|| "/tmp/screen-exchange".to_owned());
                let text = format!("Bufferfile is now '{}'", self.settings.buffer_file);
                self.note(context, &text);
            }
            "blankerprg" => match words {
                [] => {
                    let text = if self.settings.blanker.is_empty() {
                        "No blankerprg set.".to_owned()
                    } else {
                        format!("blankerprg: {}", self.settings.blanker.join(" "))
                    };
                    self.say(context, &text);
                }
                [empty] if empty.is_empty() => self.settings.blanker.clear(),
                words => self.settings.blanker = words.to_vec(),
            },
            "breaktype" | "defbreaktype" => self.choose_break(context, name, word),
            "crlf" => switch!(self.settings.crlf),
            "defbce" => switch!(self.settings.new.bce),
            "deflog" => switch!(self.settings.new.log),
            "defmonitor" => switch!(self.settings.new.monitor),
            "defsilence" => switch!(self.settings.new.silence),
            "defwrap" => switch!(self.settings.new.wrap),
            "defdynamictitle" => switch!(self.settings.new.dynamic_title),
            "defmousetrack" => switch!(self.settings.mouse),
            "defutf8" => {
                if let Some(on) = self.switched(context, name, word, false) {
                    self.settings.new.encoding = if on { Encoding::UTF8 } else { Encoding::LATIN1 };
                }
            }
            "defencoding" | "defkanji" => {
                if let Some(encoding) = self.encoding_named(context, name, &words[0]) {
                    self.settings.new.encoding = encoding;
                }
            }
            "defhstatus" => string!(self.settings.new.hstatus, "default hstatus"),
            "defflow" => {
                let flow = if words[0] == "auto" {
                    Flow::Auto
                } else if let Some(on) = self.switched(context, name, word, false) {
                    if on {
                        Flow::On
                    } else {
                        Flow::Off
                    }
                } else {
                    return true;
                };
                if words.get(1).is_some_and(|word| word != "interrupt") {
                    self.complain(context, "defflow: only 'interrupt' can follow");
                    return true;
                }
                self.settings.new.flow = flow;
            }
            "defmode" => match u32::from_str_radix(&words[0], 8)
                .ok()
                .filter(|mode| *mode <= 0o777 && !words[0].starts_with('+'))
            {
                Some(mode) => {
                    self.settings.mode = mode;
                    self.note(context, &format!("Ttymode set to {mode:o}"));
                }
                None => self.complain(context, "defmode: argument is not octal."),
            },
            "defscrollback" => {
                if let Some(lines) = self.numeric(context, name, &words[0]) {
                    self.settings.new.lines = (lines as usize).min(1 << 24);
                }
            }
            "defslowpaste" => {
                if let Some(wait) = self.numeric(context, name, &words[0]) {
                    self.settings.new.slowpaste = wait.into();
                }
            }
            "defwritelock" => {
                self.settings.new.writelock = if words[0] == "auto" {
                    Lock::Auto
                } else {
                    match self.switched(context, name, word, false) {
                        Some(true) => Lock::On,
                        Some(false) => Lock::Off,
                        None => return true,
                    }
                }
            }
            "escape" | "defescape" => match parse::two_keys(&words[0]) {
                Some(keys) => {
                    let before = self.settings.escape;
                    if name == "escape" {
                        let own = std::mem::replace(&mut self.users[context.user].escape, keys);
                        if let Some(binds) = self.binds.get_mut("") {
                            keys::move_escape(binds, own, keys);
                        }
                    }
                    // Users who had the usual characters get the new ones.
                    if name == "defescape" || context.depth > 0 {
                        self.settings.escape = keys;
                        for user in &mut self.users {
                            if user.escape == before && name == "escape" {
                                user.escape = keys;
                            }
                        }
                    }
                }
                None => self.complain(context, "two characters required after escape."),
            },
            "focusminsize" => {
                if let [w, h] = words {
                    let size = |word: &str| {
                        if matches!(word, "max" | "_") {
                            Some(usize::MAX)
                        } else {
                            parse::number(word).map(|size| size as usize)
                        }
                    };
                    match (size(w), size(h)) {
                        (Some(w), Some(h)) => self.settings.focus_least = (w, h),
                        _ => {
                            self.complain(
                                context,
                                "focusminsize: invalid argument. Give numeric argument.",
                            );
                            return true;
                        }
                    }
                    if let Some(id) = context.display {
                        self.focus_changed(id);
                    }
                } else if !words.is_empty() {
                    self.complain(context, "focusminsize: no or two arguments required");
                    return true;
                }
                let shown = |size: usize| {
                    if size == usize::MAX {
                        "max".to_owned()
                    } else {
                        size.to_string()
                    }
                };
                let (w, h) = self.settings.focus_least;
                self.note(
                    context,
                    &format!("focus min size is {} {}", shown(w), shown(h)),
                );
            }
            "hardcopy_append" => switch!(self.settings.hardcopy_append),
            "hardcopydir" => {
                if word.is_some() {
                    self.settings.hardcopy_folder = word.cloned();
                }
                let text = format!(
                    "hardcopydir is {}",
                    self.settings.hardcopy_folder.as_deref().unwrap_or("<cwd>")
                );
                self.note(context, &text);
            }
            "hardstatus" => self.set_hardstatus(context, words),
            "caption" => self.set_caption(context, words),
            "idle" => {
                match words {
                    [] => {}
                    [time, rest @ ..] => {
                        let seconds = if time == "off" {
                            0
                        } else {
                            match self.numeric(context, name, time) {
                                Some(seconds) => seconds.into(),
                                None => return true,
                            }
                        };
                        let action = if rest.is_empty() {
                            self.settings.idle.take().map_or(
                                Action {
                                    name: "blanker",
                                    words: Vec::new(),
                                },
                                |(_, action)| action,
                            )
                        } else {
                            match self.action_of(rest) {
                                Ok(action) => action,
                                Err(message) => {
                                    self.complain(context, &format!("idle: {message}"));
                                    return true;
                                }
                            }
                        };
                        self.settings.idle = (seconds > 0).then_some((seconds, action));
                        self.timers
                            .retain(|_, timer| !matches!(timer, crate::model::Timer::Idle(_)));
                        let ids: Vec<Id> = self.displays.keys().copied().collect();
                        for id in ids {
                            self.watch_idle(id);
                        }
                    }
                }
                let text = self
                    .settings
                    .idle
                    .as_ref()
                    .map_or("idle off".to_owned(), |(seconds, action)| {
                        format!("idle timeout {seconds}s, {}", action.name)
                    });
                self.note(context, &text);
            }
            "ignorecase" => switch!(
                self.settings.ignorecase,
                "Will ignore case in searches",
                "Will not ignore case in searches"
            ),
            "logfile" => match words {
                [] => {
                    let text = format!("logfile is '{}'", self.settings.log_file);
                    self.say(context, &text);
                }
                [flush, seconds] if flush == "flush" => {
                    if let Some(seconds) = self.numeric(context, name, seconds) {
                        self.settings.log_flush = seconds.into();
                        self.note(context, &format!("log flush timeout set to {seconds}s"));
                    }
                }
                [file] => {
                    self.settings.log_file = file.clone();
                    let text = format!("logfile is '{file}'");
                    self.note(context, &text);
                    // Windows that have a log go on in the new file.
                    let logging: Vec<Id> = self
                        .windows
                        .values()
                        .filter(|window| window.log.is_some())
                        .map(|window| window.id)
                        .collect();
                    for id in logging {
                        self.close_log(id);
                        if let Some(Err(message)) = self.start_log(id) {
                            self.say(context, &message);
                        }
                    }
                }
                _ => self.complain(context, "logfile: 'flush' and seconds, or a file expected"),
            },
            "logtstamp" => match (word.map(String::as_str), words.get(1)) {
                (Some("after"), seconds) => {
                    if let Some(seconds) = seconds {
                        match self.numeric(context, name, seconds) {
                            Some(seconds) => self.settings.stamp_after = seconds.into(),
                            None => return true,
                        }
                    }
                    let text = format!("timestamp printed after {}s", self.settings.stamp_after);
                    self.note(context, &text);
                }
                (Some("string"), string) => {
                    if let Some(string) = string {
                        self.settings.stamp_string.clone_from(string);
                    }
                    let text = format!(
                        "logfile timestamp is '{}'",
                        self.settings.stamp_string.trim_end_matches('\n')
                    );
                    self.note(context, &text);
                }
                (_, None) => switch!(
                    self.settings.stamp,
                    "timestamps turned on",
                    "timestamps turned off"
                ),
                _ => self.complain(
                    context,
                    "logtstamp: 'on', 'off', 'after', or 'string' expected",
                ),
            },
            "maptimeout" => {
                if let Some(word) = word {
                    match self.numeric(context, name, word) {
                        Some(wait) => self.settings.maptimeout = wait.into(),
                        None => return true,
                    }
                }
                let text = format!("maptimeout is {}ms", self.settings.maptimeout);
                self.note(context, &text);
            }
            "markkeys" => {
                let mut new = std::collections::BTreeMap::new();
                for part in words[0].split(':').filter(|part| !part.is_empty()) {
                    let Some((first, rest)) = parse::key(part) else {
                        continue;
                    };
                    let mut same = vec![first];
                    let mut rest = rest;
                    while let Some((key, more)) = rest.strip_prefix('=').and_then(parse::key) {
                        same.push(key);
                        rest = more;
                    }
                    if same.len() < 2 || !rest.is_empty() {
                        self.complain(context, "markkeys: syntax error.");
                        return true;
                    }
                    // What is written first is what the others do now.
                    for key in &same[..same.len() - 1] {
                        new.insert(*key, same[same.len() - 1]);
                    }
                }
                self.settings.mark_keys.extend(new);
            }
            "maxwin" => {
                if let Some(word) = word {
                    let Some(most) = self.numeric(context, name, word) else {
                        return true;
                    };
                    if most > self.settings.maxwin && !self.windows.is_empty() {
                        self.say(context, "may increase maxwin only when there's no window");
                        return true;
                    }
                    if most == 0 || most > 2048 {
                        self.complain(context, "maxwin: illegal number of windows");
                        return true;
                    }
                    self.settings.maxwin = most;
                } else {
                    let text = format!("maximum windows allowed: {}", self.settings.maxwin);
                    self.say(context, &text);
                }
            }
            "msgminwait" | "msgwait" => {
                if let Some(wait) = self.seconds(context, name, &words[0]) {
                    if name == "msgwait" {
                        self.settings.msgwait = wait;
                    } else {
                        self.settings.msgminwait = wait;
                    }
                    self.note(
                        context,
                        &format!("{name} set to {} seconds", wait.as_secs_f64()),
                    );
                }
            }
            "vbellwait" => {
                if let Some(wait) = self.seconds(context, name, &words[0]) {
                    self.settings.vbellwait = wait;
                    self.note(
                        context,
                        &format!("vbellwait set to {} seconds", wait.as_secs_f64()),
                    );
                }
            }
            "silencewait" => {
                if let Some(wait) = self.numeric(context, name, &words[0]) {
                    self.settings.silencewait = wait.max(1);
                    self.note(context, &format!("silencewait set to {wait} seconds"));
                }
            }
            "multiuser" => {
                if let Some(on) = self.switched(context, name, word, self.settings.multiuser) {
                    self.settings.multiuser = on;
                    self.mark_socket();
                    self.note(
                        context,
                        &says(on, "Multiuser mode enabled", "Multiuser mode disabled"),
                    );
                }
            }
            "password" => match word.map(String::as_str) {
                None => {
                    if let Some(id) = context.display {
                        self.ask(id, "New screen password:", Ask::NewPassword(None), "");
                    }
                }
                Some("none") => self.settings.password = None,
                Some(hash) => self.settings.password = Some(hash.to_owned()),
            },
            "rendition" | "sorendition" => {
                let (what, change) = if name == "sorendition" {
                    ("so", words)
                } else {
                    (words[0].as_str(), &words[1..])
                };
                let Some(what) = ["bell", "monitor", "silence", "so"]
                    .into_iter()
                    .find(|known| *known == what)
                else {
                    self.complain(context, "rendition: invalid option");
                    return true;
                };
                if change.is_empty() {
                    let text = format!(
                        "Standout attributes are '{}'",
                        self.settings
                            .renditions
                            .get("so")
                            .map_or("=s", String::as_str)
                    );
                    self.note(context, &text);
                    return true;
                }
                let change = change.join(" ");
                if crate::format::restyle(Default::default(), &change).is_none() {
                    self.complain(context, &format!("{name}: '{change}' is no rendition"));
                    return true;
                }
                self.settings.renditions.insert(what, change);
                self.redraw_all();
            }
            "shell" | "defshell" => self.settings.shell = words[0].clone(),
            "shelltitle" => self.settings.shell_title = Some(words[0].clone()),
            "startup_message" => switch!(self.settings.startup_message),
            "term" => self.settings.term = Some(words[0].clone()),
            "termcap" | "terminfo" | "termcapinfo" => self.settings.capabilities.push((
                words[0].clone(),
                words[1].clone(),
                words.get(2).cloned().unwrap_or_default(),
            )),
            "vbell" => switch!(
                self.settings.vbell,
                "switched to visual bell.",
                "switched to audible bell."
            ),
            "verbose" => {
                if let Some(on) = match word {
                    Some(_) => self.switched(context, name, word, false),
                    None => None,
                } {
                    self.settings.verbose = on;
                } else if word.is_none() {
                    let text = says(
                        self.settings.verbose,
                        "Will echo command when creating windows.",
                        "Won't echo command when creating windows.",
                    );
                    self.say(context, &text);
                }
            }
            "zombie" => match words {
                [] => (self.settings.zombie, self.settings.zombie_onerror) = (None, false),
                [keys, rest @ ..] => {
                    let found = parse::key(keys).and_then(|(first, rest)| {
                        if rest.is_empty() {
                            Some((first, None))
                        } else {
                            Some((first, Some(parse::one_key(rest)?)))
                        }
                    });
                    let Some(found) = found else {
                        self.say(context, ":zombie: one or two characters expected.");
                        return true;
                    };
                    let onerror = match rest.first().map(String::as_str) {
                        None => false,
                        Some("onerror") => true,
                        Some(_) => {
                            self.complain(context, "zombie: only 'onerror' can follow the keys");
                            return true;
                        }
                    };
                    (self.settings.zombie, self.settings.zombie_onerror) = (Some(found), onerror);
                }
            },
            "zombie_timeout" => {
                if let Some(word) = word {
                    if let Some(seconds) = self.numeric(context, name, word) {
                        self.settings.zombie_timeout = seconds.into();
                    }
                } else {
                    let text = format!(
                        "zombie polling timeout is {} seconds",
                        self.settings.zombie_timeout
                    );
                    self.say(context, &text);
                }
            }
            "debug" => self.say(
                context,
                "Sorry, screen was compiled without -DDEBUG option.",
            ),
            _ => return false,
        }
        true
    }

    fn set_hardstatus(&mut self, context: &Context, words: &[String]) {
        let before: Vec<(Id, Option<usize>)> = self
            .displays
            .keys()
            .map(|&id| (id, self.status_row(id)))
            .collect();
        let settings = &mut self.settings;
        let on = |on: bool| {
            says(
                on,
                "messages displayed on hardstatus line",
                "messages displayed on window",
            )
        };
        let Some(word) = words.first() else {
            settings.hard_on = !settings.hard_on;
            let text = on(settings.hard_on);
            return self.note(context, &text);
        };
        match word.as_str() {
            "on" | "off" if words.len() == 1 => {
                settings.hard_on = word == "on";
                let text = on(settings.hard_on);
                return self.note(context, &text);
            }
            "string" => match words.get(1) {
                Some(string) => settings.hard_string.clone_from(string),
                None => {
                    let text = format!("hardstatus string is '{}'", settings.hard_string);
                    return self.say(context, &text);
                }
            },
            word => {
                let (always, kind) = word
                    .strip_prefix("always")
                    .map_or((false, word), |kind| (true, kind));
                settings.hard = match kind {
                    "lastline" => Hard::Last,
                    "firstline" => Hard::First,
                    "message" => Hard::Message,
                    "ignore" => Hard::Ignore,
                    _ => {
                        return self.complain(
                            context,
                            "usage: hardstatus [always]lastline|ignore|message|string [string]",
                        )
                    }
                };
                settings.hard_always = always;
                if let Some(string) = words.get(1) {
                    settings.hard_string.clone_from(string);
                }
            }
        }
        for display in self.displays.values_mut() {
            display.hide_title();
        }
        for (id, row) in before {
            if self.status_row(id) == row {
                self.arrange(id);
            } else {
                self.refit(id);
            }
        }
    }

    fn set_caption(&mut self, context: &Context, words: &[String]) {
        const USAGE: &str = "usage: caption always|splitonly|string <string>";
        let mut words = words;
        if let Some(first) = words
            .first()
            .filter(|word| matches!(word.as_str(), "top" | "bottom"))
        {
            self.settings.caption_top = first == "top";
            words = &words[1..];
        }
        match words {
            [] => {}
            [string, text] if string == "string" => self.settings.caption = text.clone(),
            [string] if string == "string" => {
                let text = format!("caption string is '{}'", self.settings.caption);
                return self.say(context, &text);
            }
            [when, rest @ ..] if when == "always" || when == "splitonly" => {
                self.settings.caption_always = when == "always";
                if let Some(text) = rest.first() {
                    self.settings.caption.clone_from(text);
                }
                let ids: Vec<Id> = self.displays.keys().copied().collect();
                for id in ids {
                    self.refit(id);
                }
                return;
            }
            _ => return self.complain(context, USAGE),
        }
        self.arrange_all();
    }

    /// All the rest.
    fn run_other(&mut self, context: &Context, name: &str, words: &[String]) {
        let word = words.first();
        match name {
            "acladd" | "addacl" => {
                if words.len() == 1 || words.len() == 2 && !words[0].is_empty() {
                    self.acl_add(&words[0], words.get(1));
                } else {
                    for name in words {
                        self.acl_add(name, None);
                    }
                }
            }
            "aclchg" | "chacl" => match words {
                [names, change, list] => self.acl_change(context, names, change, list),
                _ => self.complain(context, "aclchg: users, permissions, and a list expected"),
            },
            "acldel" => self.acl_remove(context, &words[0]),
            "aclgrp" => self.acl_group(context, &words[0], words.get(1)),
            "aclumask" | "umask" => self.set_umask(context, words),
            "at" => self.at(context, words),
            "backtick" => self.set_backtick(context, words),
            "bind" => self.bind(context, words),
            "bindkey" => self.bind_key(context, words),
            "unbindall" => {
                self.binds.clear();
                self.binds.insert(String::new(), Default::default());
                self.maps_version += 1;
                self.note(context, "Unbound all keys.");
            }
            "chdir" => {
                let to = word
                    .cloned()
                    .or_else(|| self.environment.get("HOME").cloned())
                    .unwrap_or_else(|| "/".to_owned());
                let path = PathBuf::from(bu_sys::os_string(text::to_bytes(&self.folder)))
                    .join(bu_sys::os_string(text::to_bytes(&to)));
                match std::fs::metadata(&path).and_then(|data| {
                    if data.is_dir() {
                        Ok(())
                    } else {
                        Err(std::io::ErrorKind::NotADirectory.into())
                    }
                }) {
                    Ok(()) => {
                        self.folder = text::from_bytes(std::os::unix::ffi::OsStrExt::as_bytes(
                            path.as_os_str(),
                        ))
                    }
                    Err(error) => self.complain_plainly(
                        context,
                        &format!("{to}: {}", bu_diag::file_error(&error)),
                    ),
                }
            }
            "collapse" => {
                let ids: Vec<Id> = self.in_order().iter().map(|window| window.id).collect();
                for (number, id) in (0..).zip(ids) {
                    if let Some(window) = self.windows.get_mut(&id) {
                        window.number = number;
                    }
                }
                self.redraw_all();
            }
            "echo" => match words {
                [option, _] if option == "-n" => {
                    let text = words[1].clone();
                    self.say(context, &text);
                }
                [option, text] if option == "-p" => {
                    let text = self.expand_text(self.place(context), text);
                    self.say(context, &text);
                }
                words => {
                    let text = words[0].clone();
                    self.say(context, &text);
                }
            },
            "eval" => self.run_lines(
                words
                    .iter()
                    .map(|line| (context.clone(), line.clone()))
                    .collect(),
            ),
            "layout" => self.layout(context, words),
            "next" | "prev" => self.show_beside(context, name == "next"),
            "other" => {
                let other = context
                    .display
                    .and_then(|id| self.displays.get(&id))
                    .and_then(|display| display.other)
                    .filter(|id| self.windows.contains_key(id));
                // Without one before it, the next one is as good.
                match other {
                    Some(other) => self.pick(context, Some(other)),
                    None => self.show_beside(context, true),
                }
            }
            "paste" => self.paste_registers(context, words),
            "readbuf" => self.read_buffer(context, words),
            "writebuf" => self.write_buffer(context, words),
            "removebuf" => self.remove_buffer(context),
            "readreg" => self.read_register(context, words),
            "register" => self.set_register(context, words),
            "quit" => match context
                .display
                .filter(|_| context.from.is_empty() && !context.sure)
            {
                Some(id) => self.ask(
                    id,
                    "Really quit and kill all your windows [y/n]",
                    Ask::Sure(
                        Action {
                            name: "quit",
                            words: Vec::new(),
                        },
                        None,
                    ),
                    "",
                ),
                None => self.leave(),
            },
            "screen" => self.screen(context, words),
            "select" => match word.map(String::as_str) {
                None if context.asker.is_some() => {}
                None => {
                    if let Some(id) = context.display {
                        self.ask(
                            id,
                            "Switch to window: ",
                            Ask::Filled(Action {
                                name: "select",
                                words: Vec::new(),
                            }),
                            "",
                        );
                    }
                }
                Some("-") => self.pick(context, None),
                Some(".") => {}
                Some(name) => match self.window_named(name) {
                    Some(window)
                        if context
                            .display
                            .and_then(|id| self.displays.get(&id))
                            .is_some_and(|display| display.window() == Some(window)) =>
                    {
                        let text = self
                            .windows
                            .get(&window)
                            .map(|window| {
                                format!(
                                    "This IS window {} ({}).",
                                    window.number,
                                    self.title_of(context, window.id)
                                )
                            })
                            .unwrap_or_default();
                        self.report(context, &text);
                    }
                    Some(window) => self.pick(context, Some(window)),
                    None if parse::number(name).is_some() => {
                        let text = self.windows_text(context, None);
                        self.say(context, &text);
                    }
                    None => self.refuse(
                        context,
                        "select: invalid argument. Give window number or name.",
                    ),
                },
            },
            "sessionname" => match word {
                None => {
                    let text = format!("This session is named '{}'", self.full_name());
                    self.note(context, &text);
                }
                Some(name) => self.rename(context, name),
            },
            "setenv" => match words {
                [name, value] => {
                    self.environment.insert(name.clone(), value.clone());
                }
                [name] => {
                    if let Some(id) = context.display {
                        self.ask(
                            id,
                            &format!("Enter value for {name}: "),
                            Ask::Word(Action {
                                name: "setenv",
                                words: words.to_vec(),
                            }),
                            "",
                        );
                    }
                }
                _ => {
                    if let Some(id) = context.display {
                        self.ask(id, "Setenv: Enter variable name: ", Ask::Variable, "");
                    }
                }
            },
            "unsetenv" => {
                self.environment.remove(&words[0]);
            }
            // Only a file can wait: what is typed goes on by itself.
            "sleep" => {
                if let Some(wait) = self
                    .seconds(context, name, &words[0])
                    .filter(|_| context.depth > 0)
                {
                    let number = self.counted();
                    self.asleep = Some((number, VecDeque::new()));
                    self.after(wait, crate::model::Timer::Sleep(number));
                }
            }
            "sort" => {
                if context.display.is_some() && !context.from.starts_with('-') && context.depth == 0
                {
                    return self.say(
                        context,
                        "Sorting inside a window is not allowed. Push CTRL-a \" and try again",
                    );
                }
                let mut all: Vec<(String, u32, Id)> = self
                    .windows
                    .values()
                    .map(|window| (window.title.clone(), window.number, window.id))
                    .collect();
                let mut numbers: Vec<u32> = all.iter().map(|(_, number, _)| *number).collect();
                numbers.sort_unstable();
                all.sort();
                for (number, (.., id)) in numbers.into_iter().zip(all) {
                    if let Some(window) = self.windows.get_mut(&id) {
                        window.number = number;
                    }
                }
                self.redraw_all();
            }
            "source" => {
                if context.depth >= 10 {
                    return self.complain(
                        context,
                        &format!("source {}: recursion limit reached", words[0]),
                    );
                }
                let name = match (words[0].strip_prefix("~/"), self.environment.get("HOME")) {
                    (Some(rest), Some(home)) => format!("{home}/{rest}"),
                    _ => words[0].clone(),
                };
                let file = bu_sys::os_string(text::to_bytes(&name));
                // Beside the file that asks for it, or in the folder of the session.
                let beside = if context.depth > 0 {
                    Path::new(&bu_sys::os_string(text::to_bytes(&context.from)))
                        .parent()
                        .map(|folder| folder.join(&file))
                } else {
                    None
                };
                let folder = PathBuf::from(bu_sys::os_string(text::to_bytes(
                    context.folder.as_ref().unwrap_or(&self.folder),
                )))
                .join(&file);
                let path = beside.filter(|path| path.exists()).unwrap_or(folder);
                if let Err(error) = self.source(context, &path) {
                    self.refuse(
                        context,
                        &format!("source {name}: {}", bu_diag::file_error(&error)),
                    );
                }
            }
            "time" => {
                let string = word.unwrap_or(&self.settings.time_string).clone();
                let text = self.expand_text(self.place(context), &string);
                self.say(context, &text);
            }
            "version" => self.say(context, &crate::front::version()),
            "wall" => {
                let text = format!("{}: {}", self.users[context.user].name, words[0]);
                self.tell_all(&text);
            }
            "windows" => {
                let text = self.windows_text(context, word.map(String::as_str));
                self.say(context, &text);
            }
            _ => {}
        }
    }

    /// A complaint of the system, without the command.
    fn complain_plainly(&mut self, context: &Context, text: &str) {
        self.say_with(context, text, 1);
    }

    /// Who reads what a command says.
    fn reader(&self, context: &Context) -> usize {
        context
            .display
            .filter(|_| context.asker.is_none())
            .and_then(|id| self.displays.get(&id))
            .map_or(context.user, |display| display.user)
    }

    fn title_of(&self, context: &Context, id: Id) -> &str {
        self.windows
            .get(&id)
            .map_or("", |window| self.title_for(self.reader(context), window))
    }

    fn place(&self, context: &Context) -> Place {
        Place {
            display: context.display,
            user: Some(self.reader(context)),
            focus: true,
            ..Place::of(context.window)
        }
    }

    fn windows_text(&self, context: &Context, string: Option<&str>) -> String {
        let string = string.unwrap_or("%Lw");
        // Each window has its own line in a format that says something about one.
        if string != "%Lw" {
            let lines: Vec<String> = self
                .in_order()
                .iter()
                .map(|window| {
                    self.expand_text(
                        Place {
                            window: Some(window.id),
                            ..self.place(context)
                        },
                        string,
                    )
                })
                .collect();
            return lines.concat();
        }
        self.expand_text(self.place(context), string)
    }

    /// Show a window at the display, or make it the one for the next display.
    fn pick(&mut self, context: &Context, window: Option<Id>) {
        if window.is_some() && !self.has_right(context.user, self.window(window), 'r') {
            let user = self.users[context.user].name.clone();
            return self.refuse(context, &format!("select: permission denied (user {user})"));
        }
        // Without a display there is nothing to choose a window for but the commands after this one.
        if let Some(id) = context.display {
            self.show_window(id, window);
        } else {
            self.picked = Some(window);
        }
    }

    fn show_beside(&mut self, context: &Context, next: bool) {
        let group = self.window(context.window).and_then(|window| window.group);
        let all: Vec<(u32, Id)> = self
            .in_order()
            .iter()
            .filter(|window| {
                window.group == group && self.has_right(context.user, Some(window), 'r')
            })
            .map(|window| (window.number, window.id))
            .collect();
        let own = self.window(context.window).map(|window| window.number);
        let found = match (own, next) {
            (Some(own), true) => all.iter().find(|(number, _)| *number > own).or(all.first()),
            (Some(own), false) => all
                .iter()
                .rev()
                .find(|(number, _)| *number < own)
                .or(all.last()),
            (None, true) => all.first(),
            (None, false) => all.last(),
        };
        match found {
            Some((_, id)) if Some(*id) != context.window => self.pick(context, Some(*id)),
            _ => self.say(context, "No other window."),
        }
    }

    fn screen(&mut self, context: &Context, words: &[String]) {
        let mut new = New::default();
        let mut words = words.iter().peekable();
        while let Some(word) = words.next_if(|word| word.starts_with('-') && word.len() > 1) {
            if word == "--" {
                break;
            }
            let mut letters = word[1..].chars();
            while let Some(letter) = letters.next() {
                let rest = letters.as_str();
                let mut value = || {
                    if rest.is_empty() {
                        words.next().cloned()
                    } else {
                        Some(rest.to_owned())
                    }
                };
                match letter {
                    'f' => {
                        new.flow = Some(match rest {
                            "n" | "0" => Flow::Off,
                            "a" => Flow::Auto,
                            "" | "y" | "1" => Flow::On,
                            _ => {
                                return self
                                    .complain(context, &format!("screen: unknown option '{word}'"))
                            }
                        });
                        break;
                    }
                    't' | 'T' | 'h' | 'k' => {
                        let Some(value) = value() else {
                            return self
                                .complain(context, &format!("screen: -{letter} needs a value"));
                        };
                        match letter {
                            'h' => match parse::number(&value) {
                                Some(lines) => new.lines = Some(lines as usize),
                                None => return self.complain(context, "screen: -h needs a number"),
                            },
                            'T' => new.term = Some(value),
                            _ => new.title = Some(value),
                        }
                        break;
                    }
                    // What is known about the outer terminal is always told, and there is no login entry to be made.
                    'a' | 'A' | 'l' => {
                        if letter == 'l' && rest == "n" {
                            break;
                        }
                    }
                    'L' => new.log = true,
                    'M' => new.monitor = true,
                    _ => {
                        return self
                            .complain(context, &format!("screen: unknown option '-{letter}'"))
                    }
                }
            }
        }
        if let Some(number) = words.peek().and_then(|word| parse::number(word)) {
            new.number = Some(number);
            words.next();
        }
        new.words = words.cloned().collect();
        // A script does not change what someone looks at in a file, but the last window of a file is shown.
        if let Err(message) = self.new_window(context, new) {
            self.say(context, &message);
        }
    }

    fn bind(&mut self, context: &Context, words: &[String]) {
        let (class, words) = match words {
            [option, class, rest @ ..] if option == "-c" => (class.clone(), rest),
            [option] if option == "-c" => {
                return self.complain(context, "bind: no class was given")
            }
            words => (String::new(), words),
        };
        let Some((key, command)) = words.split_first() else {
            return self.complain(context, "bind: at least one argument required");
        };
        let Some(key) = parse::one_key(key) else {
            return self.complain(context, "bind: character, ^x, or (octal) \\032 expected.");
        };
        if command.is_empty() {
            if let Some(keys) = self.binds.get_mut(&class) {
                keys.remove(&key);
            }
            return;
        }
        match self.action_of(command) {
            Ok(action) => {
                self.binds.entry(class).or_default().insert(key, action);
            }
            Err(message) => self.complain(context, &format!("bind: {message}")),
        }
    }

    fn bind_key(&mut self, context: &Context, words: &[String]) {
        let (mut table, mut application, mut patient, mut named) =
            (keys::USER, false, false, false);
        let mut words = words;
        while let Some((word, rest)) = words
            .split_first()
            .filter(|(word, _)| word.starts_with('-') && word.len() > 1)
        {
            for letter in word[1..].chars() {
                match letter {
                    'd' => table = keys::USUAL,
                    'm' => table = keys::COPY,
                    'a' => application = true,
                    't' => patient = true,
                    'k' => named = true,
                    _ => {
                        return self
                            .complain(context, &format!("bindkey: invalid option -{letter}"))
                    }
                }
            }
            words = rest;
        }
        let Some((key, command)) = words.split_first() else {
            if let Some(id) = context.display {
                self.show_maps(id, table);
            }
            return;
        };
        if named && !keys::is_name(key) {
            return self.complain(context, &format!("bindkey: unknown key '{key}'"));
        }
        let key = if named {
            Key::Named(key.clone())
        } else {
            Key::Bytes(text::to_bytes(key))
        };
        if matches!(&key, Key::Bytes(bytes) if bytes.is_empty()) {
            return self.complain(context, "bindkey: empty string makes no sense");
        }
        let action = if command.is_empty() {
            None
        } else {
            match self.action_of(command) {
                Ok(action) => Some(action),
                Err(message) => return self.complain(context, &format!("bindkey: {message}")),
            }
        };
        self.maps[table].retain(|line| line.key != key || line.application != application);
        if let Some(action) = action {
            self.maps[table].push(Mapped {
                key,
                application,
                patient,
                action,
            });
        }
        self.maps_version += 1;
    }

    fn set_backtick(&mut self, context: &Context, words: &[String]) {
        let mut numbers = Vec::new();
        for word in words.iter().take(3) {
            match parse::number(word) {
                Some(number) => numbers.push(number),
                None => return self.complain(context, "backtick: argument is not decimal."),
            }
        }
        match (&numbers[..], words.len()) {
            (&[id], 1) => {
                self.remove_backtick(id);
                self.redraw_all();
            }
            (&[id, lifespan, refresh], 4..) => {
                self.add_backtick(id, lifespan.into(), refresh.into(), words[3..].to_vec());
                self.redraw_all();
            }
            _ => self.complain(
                context,
                "backtick: a number, two times, and a program expected",
            ),
        }
    }

    /// Run a command for other windows or displays.
    fn at(&mut self, context: &Context, words: &[String]) {
        let (name, command) = (&words[0], &words[1..]);
        let action = match self.action_of(command) {
            Ok(action) => action,
            Err(message) => return self.complain(context, &message),
        };
        let note = format!(
            "command from {}: {}",
            self.users[context.user].name,
            command.join(" ")
        );
        let places: Vec<Context> = match name.chars().last() {
            Some(kind @ ('*' | '%')) => {
                let name = &name[..name.len() - 1];
                let tty = |display: &crate::model::Display| {
                    let tty = display.tty.strip_prefix("/dev/").unwrap_or(&display.tty);
                    tty.starts_with(name)
                        || tty
                            .strip_prefix("tty")
                            .is_some_and(|tty| tty.starts_with(name))
                        || display.tty.starts_with(name)
                };
                self.displays
                    .values()
                    .filter(|display| {
                        !display.ending
                            && if kind == '*' {
                                name.is_empty() || self.users[display.user].name == name
                            } else {
                                tty(display)
                            }
                    })
                    .map(|display| (display.id, display.window()))
                    .collect::<Vec<_>>()
                    .into_iter()
                    .map(|(id, window)| Context {
                        display: Some(id),
                        window,
                        ..context.clone()
                    })
                    .collect()
            }
            _ => {
                let name = name.strip_suffix('#').unwrap_or(name);
                let ids: Vec<Id> = match parse::number(name) {
                    Some(number) => self
                        .numbered(number)
                        .map(|window| window.id)
                        .into_iter()
                        .collect(),
                    None => self
                        .in_order()
                        .iter()
                        .filter(|window| window.title.starts_with(name))
                        .map(|window| window.id)
                        .collect(),
                };
                ids.into_iter()
                    .map(|id| Context {
                        display: self
                            .showing(id)
                            .find(|display| !display.ending)
                            .map(|display| display.id),
                        window: Some(id),
                        ..context.clone()
                    })
                    .collect()
            }
        };
        if places.is_empty() {
            let (what, name) = match name.chars().last() {
                Some('*') => ("user", &name[..name.len() - 1]),
                Some('%') => ("display", &name[..name.len() - 1]),
                _ => ("window", name.as_str()),
            };
            return self.refuse(context, &format!("at '{name}': no such {what}."));
        }
        for place in places {
            if let Some(id) = place.display {
                self.tell(id, &note);
            }
            self.act(&place, &action);
        }
    }

    fn rename(&mut self, context: &Context, name: &str) {
        if name.is_empty()
            || name.contains('/')
            || name.starts_with('.')
            || name.contains(|c: char| c.is_control())
            || name.len() > 80
        {
            return self.complain(context, &format!("bad session name '{name}'"));
        }
        let path = self
            .socket
            .with_file_name(bu_sys::os_string(text::to_bytes(&format!(
                "{}.{name}",
                self.pid
            ))));
        if path == self.socket {
            return;
        }
        // Nothing is replaced: another session could have it.
        if std::fs::symlink_metadata(&path).is_ok() {
            return self.refuse(context, &format!("sessionname: '{name}' is taken"));
        }
        match std::fs::rename(&self.socket, &path) {
            Ok(()) => {
                self.socket = path;
                self.start.name = name.to_owned();
                self.redraw_all();
            }
            Err(error) => self.refuse(
                context,
                &format!("sessionname: {}", bu_diag::file_error(&error)),
            ),
        }
    }
}
