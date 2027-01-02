//! Windows: how they begin and end, what their programs write and get, and who shows them.
use crate::{
    format::Place,
    log::Log,
    model::{Context, Flow, Id, Lock, Over, Session, Timer, Window},
    server::{LINE, WINDOW},
};
use bu_mux::{history::History, program, text};
use bu_sys::{
    events::Interest,
    terminal::{Termios, Winsize},
};
use libvt::{Notice, TermEmu};
use std::{
    os::{fd::AsFd, unix::process::CommandExt},
    process::Command,
    time::{Duration, Instant},
};

/// What `screen` asks for in a new window. All that is missing is as the defaults say.
#[derive(Default)]
pub struct New {
    pub words: Vec<String>,
    pub title: Option<String>,
    pub number: Option<u32>,
    pub flow: Option<Flow>,
    pub term: Option<String>,
    pub lines: Option<usize>,
    pub log: bool,
    pub monitor: bool,
}

/// So long can someone read that a program did not start.
pub const FAILED: Duration = Duration::from_secs(2);

/// Whether a name fits a pattern with `*` and `?`.
pub fn glob(pattern: &str, name: &str) -> bool {
    let (pattern, name): (Vec<char>, Vec<char>) =
        (pattern.chars().collect(), name.chars().collect());
    let (mut p, mut n, mut star) = (0, 0, None);
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, n));
                p += 1;
            }
            Some(&c) if c == '?' || c == name[n] => {
                p += 1;
                n += 1;
            }
            _ => match star {
                Some((at, from)) => {
                    star = Some((at, from + 1));
                    (p, n) = (at + 1, from + 1);
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

/// The bytes for a text as termcap has it.
pub fn unescaped(value: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = value.chars().peekable();
    while let Some(c) = rest.next() {
        match c {
            '^' => match rest.next() {
                Some('?') => out.push(127),
                Some(c) => out.push(c as u8 & 31),
                None => out.push(b'^'),
            },
            '\\' => match rest.next() {
                Some('E' | 'e') => out.push(27),
                Some('n') => out.push(b'\n'),
                Some('r') => out.push(b'\r'),
                Some('t') => out.push(b'\t'),
                Some('b') => out.push(8),
                Some('f') => out.push(12),
                Some(first @ '0'..='7') => {
                    let mut value = first as u32 - 48;
                    for _ in 0..2 {
                        if let Some(next) = rest.next_if(|c| c.is_digit(8)) {
                            value = value * 8 + next as u32 - 48;
                        }
                    }
                    out.push(value as u8);
                }
                Some(c) => out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
                None => out.push(b'\\'),
            },
            c => out.extend(text::to_bytes(c.encode_utf8(&mut [0; 4]))),
        }
    }
    out
}

/// What a program wrote, as a text and nothing more: no controls, not even those of eight bits, and no end of memory.
pub fn cleaned(bytes: &[u8]) -> String {
    without_controls(&text::from_bytes(&bytes[..bytes.len().min(1024)]))
}

pub fn without_controls(text: &str) -> String {
    text.replace(
        |c: char| c.is_control() || text::byte(c).is_some_and(|byte| byte < 0xa0),
        "",
    )
}

pub fn winsize((w, h): (usize, usize)) -> Winsize {
    let short = |n: usize| u16::try_from(n).unwrap_or(u16::MAX);
    Winsize {
        ws_row: short(h),
        ws_col: short(w),
        ws_xpixel: 0,
        ws_ypixel: 0,
    }
}

/// What programs in windows read about their terminal in `TERMCAP`. The `~` stand for the size.
const TERMCAP: &str = concat!(
    r"DO=\E[%dB:LE=\E[%dD:RI=\E[%dC:UP=\E[%dA:bs:bt=\E[Z:cd=\E[J:ce=\E[K:cl=\E[H\E[J:cm=\E[%i%d;%dH:ct=\E[3g:do=^J:nd=\E[C:pt:rc=\E8:rs=\Ec:sc=\E7:st=\EH:up=\EM:",
    r"le=^H:bl=^G:cr=^M:it#8:ho=\E[H:nw=\EE:ta=^I:is=\E)0:li#~:co#~:am:xn:xv:LP:sr=\EM:al=\E[L:AL=\E[%dL:cs=\E[%i%d;%dr:dl=\E[M:DL=\E[%dM:dc=\E[P:DC=\E[%dP:im=\E[4h:ei=\E[4l:mi:",
    r"IC=\E[%d@:ks=\E[?1h\E=:ke=\E[?1l\E>:vi=\E[?25l:ve=\E[34h\E[?25h:vs=\E[34l:ti=\E[?1049h:te=\E[?1049l:us=\E[4m:ue=\E[24m:so=\E[3m:se=\E[23m:mb=\E[5m:md=\E[1m:mh=\E[2m:mr=\E[7m:me=\E[m:",
    r"ms:Co#8:pa#64:AF=\E[3%dm:AB=\E[4%dm:op=\E[39;49m:AX:vb=\Eg:G0:as=\E(0:ae=\E(B:ac=\140\140aaffggjjkkllmmnnooppqqrrssttuuvvwwxxyyzz{{||}}~~..--++,,hhII00:Km=\E[<:k0=\E[10~:k1=\EOP:",
    r"k2=\EOQ:k3=\EOR:k4=\EOS:k5=\E[15~:k6=\E[17~:k7=\E[18~:k8=\E[19~:k9=\E[20~:k;=\E[21~:F1=\E[23~:F2=\E[24~:kB=\E[Z:kh=\E[1~:@1=\E[1~:kH=\E[4~:@7=\E[4~:kN=\E[6~:kP=\E[5~:kI=\E[2~:kD=\E[3~:",
    r"ku=\EOA:kd=\EOB:kr=\EOC:kl=\EOD:km:"
);

/// The first word of a line after the end of the prompt.
fn command_after(line: &str, prompt: &str) -> Option<String> {
    let at = if prompt.is_empty() {
        0
    } else {
        line.rfind(prompt)? + prompt.len()
    };
    line[at..].split_whitespace().next().map(str::to_owned)
}

impl Session {
    /// The parts of the entry in `TERMCAP`.
    pub fn termcap(&self, term: &str, outside: &str, (w, h): (usize, usize)) -> (String, String) {
        let mut own = String::new();
        for part in crate::displays::capabilities(&self.settings.capabilities, outside, true) {
            own.push_str(&part);
            own.push(':');
        }
        let sized =
            TERMCAP
                .replacen("li#~", &format!("li#{h}"), 1)
                .replacen("co#~", &format!("co#{w}"), 1);
        (
            format!("SC|{term}|VT 100/ANSI X3.64 virtual terminal:"),
            own + &sized,
        )
    }

    /// The name of the terminal in a window.
    fn term_for(&self, display: Option<Id>, given: Option<&str>, w: usize) -> String {
        let known = |term: &str| bu_terminfo::Entry::load(std::ffi::OsStr::new(term)).is_ok();
        let names = match given.or(self.settings.term.as_deref()) {
            Some(term) => vec![term.to_owned()],
            None => {
                let mut names = Vec::new();
                // With -a a program sees what this terminal can do, whatever the outer one can.
                if let Some(display) = display
                    .and_then(|id| self.displays.get(&id))
                    .filter(|_| !self.start.all_capabilities)
                {
                    names.push(format!("screen.{}", display.term));
                }
                if w >= 132 {
                    names.push("screen-w".to_owned());
                }
                names.push("screen".to_owned());
                names
            }
        };
        names
            .into_iter()
            .find(|name| known(name))
            .unwrap_or_else(|| "vt100".to_owned())
    }

    /// Start a program on a terminal of its own. Without words, it is the shell.
    pub fn start_program(
        &self,
        words: &[String],
        more: &[(String, String)],
        folder: &str,
        size: (usize, usize),
        utf8: bool,
        modes: Option<&Termios>,
    ) -> Result<(std::fs::File, i32, String), String> {
        let os = |text: &str| bu_sys::os_string(text::to_bytes(text));
        let shell = &self.settings.shell;
        let (name, mut child) = match words {
            [] => {
                // A dash asks for a login shell.
                let path = shell.strip_prefix('-').unwrap_or(shell);
                let mut child = Command::new(os(path));
                if path != shell {
                    child.arg0(os(shell));
                }
                (path, child)
            }
            [program, rest @ ..] => {
                let path = program.strip_prefix('-').filter(|path| !path.is_empty());
                let mut child = Command::new(os(path.unwrap_or(program)));
                if path.is_some() {
                    child.arg0(os(program));
                }
                child.args(rest.iter().map(|word| os(word)));
                (path.unwrap_or(program), child)
            }
        };
        child.env_clear();
        for (name, value) in self
            .environment
            .iter()
            .chain(more.iter().map(|(name, value)| (name, value)))
        {
            child.env(os(name), os(value));
        }
        child.env("STY", os(&self.full_name()));
        let home = self.environment.get("HOME").map_or("/", String::as_str);
        let folder = [folder, home]
            .into_iter()
            .find(|folder| std::path::Path::new(&os(folder)).is_dir())
            .unwrap_or("/");
        child.current_dir(os(folder)).env("PWD", os(folder));
        program::start(child, &winsize(size), utf8, modes)
            .map_err(|error| format!("Cannot exec '{name}': {}", bu_diag::file_error(&error)))
    }

    /// Make a window, and show it where it was asked for.
    pub fn new_window(&mut self, context: &Context, new: New) -> Result<(), String> {
        let taken = |number: &u32| self.numbered(*number).is_some();
        let most = self.settings.maxwin;
        let first = new.number.filter(|number| *number < most).unwrap_or(0);
        let Some(number) = (first..most).chain(0..first).find(|number| !taken(number)) else {
            return Err("No more windows.".to_owned());
        };
        let id = self.counted() as Id;
        let shown = context.display.and_then(|id| self.displays.get(&id));
        let size = match shown {
            Some(display) => (display.region().w.max(1), display.region().h.max(1)),
            None => crate::displays::sane(self.start.size),
        };
        let defaults = self.settings.new.clone();
        let is_group = new
            .words
            .first()
            .is_some_and(|word| word.starts_with("//group"));
        if let Some(kind) = new
            .words
            .first()
            .and_then(|word| word.strip_prefix("//"))
            .filter(|_| !is_group)
        {
            return Err(format!("//{kind}: only //group is known here"));
        }
        let title = new.title.or_else(|| {
            if new.words.is_empty() {
                self.settings.shell_title.clone()
            } else {
                None
            }
        });
        let (title, auto) = match title {
            Some(title) => split_title(&title),
            None => {
                let program = new.words.first().unwrap_or(&self.settings.shell);
                (
                    program.rsplit('/').next().unwrap_or(program).to_owned(),
                    None,
                )
            }
        };
        let group = self.window(context.window).and_then(|window| {
            if window.is_group {
                Some(window.id)
            } else {
                window.group
            }
        });
        let mut vt = TermEmu::new_screen_pane(size.0, size.1);
        vt.allow(self.settings.altscreen, true);
        vt.erase_with_color(defaults.bce);
        vt.set_autowrap(defaults.wrap);
        let folder = context
            .folder
            .clone()
            .unwrap_or_else(|| self.folder.clone());
        let mut window = Window {
            id,
            number,
            given_title: title.clone(),
            title,
            auto_title: auto,
            awaits: 0,
            hstatus: defaults.hstatus.clone(),
            words: new.words,
            term: new.term,
            folder,
            environment: Vec::new(),
            program: None,
            pid: 0,
            tty: String::new(),
            ended: None,
            is_zombie: false,
            is_line: false,
            line: None,
            vt,
            history: History {
                limit: new.lines.unwrap_or(defaults.lines),
                is_exact: true,
                ..History::default()
            },
            typed: Default::default(),
            paste: Default::default(),
            paste_due: false,
            slowpaste: defaults.slowpaste,
            flow: new.flow.unwrap_or(
                if defaults.flow == Flow::Auto && context.display.is_none() {
                    Flow::On
                } else {
                    defaults.flow
                },
            ),
            monitor: new.monitor || defaults.monitor,
            silence: defaults.silence.then_some(self.settings.silencewait),
            quiet: 0,
            heard: Instant::now(),
            echoes: true,
            bell: false,
            active: false,
            silent: false,
            log: None,
            lock: defaults.writelock,
            writer: None,
            encoding: defaults.encoding,
            reader: Default::default(),
            bce: defaults.bce,
            dynamic_title: defaults.dynamic_title,
            group,
            is_group,
            exec: None,
            held: false,
            used: 0,
            access: self.first_access(context.user),
        };
        let mut failed = None;
        if !is_group {
            if let Err(message) = self.launch(&mut window, context.display) {
                failed = Some(message);
            }
        }
        if self.settings.verbose {
            if let Some(display) = context.display {
                let words = if window.words.is_empty() {
                    self.settings.shell.clone()
                } else {
                    window.words.join(" ")
                };
                self.tell(display, &words);
            }
        }
        window.used = self.counted();
        self.windows.insert(id, window);
        if new.log || defaults.log {
            self.start_log(id);
        }
        self.picked = Some(Some(id));
        if let Some(display) = context.display {
            if context.unseen {
                self.redraw_all();
            } else {
                self.show_window(display, Some(id));
            }
        } else if self
            .parted
            .is_none_or(|parted| !self.windows.contains_key(&parted))
        {
            self.current = Some(id);
        }
        if let Some(message) = failed {
            // Such a window goes by itself, after its reason was there to read.
            self.after(
                if context.display.is_some() {
                    FAILED
                } else {
                    Duration::ZERO
                },
                Timer::Gone(id, 0),
            );
            return Err(message);
        }
        Ok(())
    }

    fn launch(&mut self, window: &mut Window, display: Option<Id>) -> Result<(), String> {
        // Half a character of the program before is not a part of the first one of this.
        window.reader = Default::default();
        window.is_line = window
            .words
            .first()
            .is_some_and(|word| crate::line::is_line(word));
        if window.is_line {
            let failed = |error: std::io::Error| {
                format!(
                    "Cannot exec '{}': {}",
                    window.words[0],
                    bu_diag::file_error(&error)
                )
            };
            let line = crate::line::Line::begin(&window.words).map_err(failed)?;
            self.poller
                .add(line.bell(), LINE | u64::from(window.id), Interest::Read)
                .map_err(failed)?;
            self.after(crate::line::LONG, Timer::Line(window.id));
            (
                window.line,
                window.pid,
                window.tty,
                window.ended,
                window.is_zombie,
            ) = (Some(line), 0, window.words[0].clone(), None, false);
            return Ok(());
        }
        let size = window.size();
        let term = self.term_for(display, window.term.as_deref(), size.0);
        let outside = display
            .and_then(|id| self.displays.get(&id))
            .map(|display| display.term.clone())
            .unwrap_or_default();
        let (names, parts) = self.termcap(&term, &outside, size);
        let shell = self.settings.shell.trim_start_matches('-').to_owned();
        window.environment = [
            ("SHELL", shell),
            ("TERM", term),
            ("TERMCAP", names + &parts),
            ("WINDOW", window.number.to_string()),
        ]
        .map(|(name, value)| (name.to_owned(), value))
        .to_vec();
        let modes = display
            .and_then(|id| self.displays.get(&id))
            .and_then(|display| display.modes);
        let (master, pid, tty) = self.start_program(
            &window.words,
            &window.environment,
            &window.folder,
            size,
            false,
            modes.as_ref(),
        )?;
        window
            .typed
            .join(&master, &mut self.poller, WINDOW | u64::from(window.id))
            .map_err(|error| bu_diag::file_error(&error).to_string())?;
        (
            window.program,
            window.pid,
            window.tty,
            window.ended,
            window.is_zombie,
        ) = (Some(master), pid, tty, None, false);
        Ok(())
    }

    /// The environment of a program that comes into a window later.
    pub fn window_environment(&self, id: Id) -> Vec<(String, String)> {
        let own = self
            .windows
            .get(&id)
            .map(|window| window.environment.clone())
            .unwrap_or_default();
        self.environment
            .iter()
            .map(|(name, value)| (name.clone(), value.clone()))
            .chain([("STY".to_owned(), self.full_name())])
            .chain(own)
            .collect()
    }

    /// Start the program of a dead window again.
    pub fn revive(&mut self, id: Id) {
        let Some(mut window) = self.windows.remove(&id) else {
            return;
        };
        let mut failed = None;
        if window.is_zombie {
            let display = self.showing(id).next().map(|display| display.id);
            if let Err(message) = self.launch(&mut window, display) {
                failed = Some(message);
            }
            window.vt.feed(b"\r\n");
        }
        self.windows.insert(id, window);
        self.redraw_window(id);
        if let Some(message) = failed {
            let shown: Vec<Id> = self.showing(id).map(|display| display.id).collect();
            for display in shown {
                self.tell(display, &message);
            }
        }
    }

    /// A window by its number, its title, or how that begins. Programs choose titles, and so a number is never one.
    pub fn window_named(&self, name: &str) -> Option<Id> {
        if let Some(number) = crate::parse::number(name) {
            return self.numbered(number).map(|window| window.id);
        }
        let all = self.in_order();
        all.iter()
            .find(|window| window.title == name)
            .or_else(|| {
                all.iter()
                    .find(|window| !name.is_empty() && window.title.starts_with(name))
            })
            .map(|window| window.id)
    }

    pub fn swap_numbers(&mut self, a: Id, b: Id) {
        let (Some(first), Some(second)) = (
            self.windows.get(&a).map(|window| window.number),
            self.windows.get(&b).map(|window| window.number),
        ) else {
            return;
        };
        if let Some(window) = self.windows.get_mut(&a) {
            window.number = second;
        }
        if let Some(window) = self.windows.get_mut(&b) {
            window.number = first;
        }
        self.redraw_all();
    }

    /// Show a window in the region with the focus, or nothing.
    pub fn show_window(&mut self, id: Id, window: Option<Id>) {
        let used = self.counted();
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        let user = display.user;
        let region = display.region_mut();
        let before = region.window;
        if before == window && window.is_some() {
            region.over.retain(|over| matches!(over, Over::Copy(_)));
            display.dirty = true;
            return;
        }
        region.over.clear();
        (region.window, region.left, region.top) = (window, 0, 0);
        display.scrolled = None;
        if before.is_some() {
            display.other = before;
        } else if display.other == window {
            display.other = None;
        }
        if window.is_some() {
            (self.previous, self.current) = (before, window);
        }
        if let Some(own) = self.window_mut(window) {
            own.used = used;
            (own.bell, own.active, own.silent) = (false, false, false);
            if own.lock == Lock::Auto && own.writer.is_none() {
                own.writer = Some(user);
            }
            if own.is_group {
                if let Some(display) = self.displays.get_mut(&id) {
                    display
                        .region_mut()
                        .over
                        .push(Over::Windows(crate::lists::Windows::of_group(window)));
                }
            }
        }
        if let Some(before) = before {
            self.window_left(before, user);
        }
        self.arrange(id);
        self.redraw_all();
    }

    /// A display does not show a window any longer.
    pub fn window_left(&mut self, id: Id, user: usize) {
        let seen = self.showing(id).next().is_some();
        let mine = self.showing(id).any(|display| display.user == user);
        self.settle_held(id);
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        if !mine && window.lock == Lock::Auto && window.writer == Some(user) {
            window.writer = None;
        }
        if !seen {
            window.heard = Instant::now();
            self.watch_silence(id);
        }
    }

    /// Whether nobody is in copy mode in a window any longer, and it can go on.
    pub fn settle_held(&mut self, id: Id) {
        let held = self.displays.values().any(|display| {
            display
                .layout
                .regions
                .values()
                .any(|region| region.window == Some(id) && region.copies())
        });
        let Some(window) = self
            .windows
            .get_mut(&id)
            .filter(|window| window.held != held)
        else {
            return;
        };
        window.held = held;
        window.typed.mute = held
            || window
                .exec
                .as_ref()
                .is_some_and(|exec| exec.files[0] == b'!');
        if let Some(program) = &window.program {
            window
                .typed
                .watch(program, &mut self.poller, WINDOW | u64::from(id));
        }
    }

    pub fn resize_window(&mut self, id: Id, w: usize, h: usize) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        let (w, h) = crate::displays::limited((w, h));
        if window.vt.size() == (w, h) {
            return;
        }
        bu_mux::history::resize_from_bottom(&mut window.vt, &mut window.history, w, h);
        if let Some(program) = &window.program {
            let _ = bu_sys::terminal::set_window_size(program.as_fd(), &winsize((w, h)));
        }
        self.redraw_window(id);
    }

    /// Whether a user can type in a window now.
    pub fn may_type(&self, user: usize, window: Option<Id>) -> bool {
        self.window(window).is_some_and(|window| {
            self.has_right(user, Some(window), 'w')
                && (window.lock == Lock::Off || window.writer.is_none_or(|writer| writer == user))
        })
    }

    /// What was typed at a display, for the program in a window.
    pub fn type_to_window(&mut self, id: Id, window: Option<Id>, bytes: &[u8]) {
        let Some(user) = self.displays.get(&id).map(|display| display.user) else {
            return;
        };
        let zombie = self.settings.zombie;
        let Some(own) = self.window(window) else {
            return;
        };
        if !self.may_type(user, window) {
            return self.tell(
                id,
                &format!("write: permission denied (user {})", self.users[user].name),
            );
        }
        if own.is_zombie {
            for &key in bytes {
                match zombie {
                    Some((kill, _)) if kill == key => return self.close_window(own_id(window)),
                    Some((_, Some(revive))) if revive == key => return self.revive(own_id(window)),
                    // Nobody could take it away by a key.
                    None => return self.close_window(own_id(window)),
                    _ => {}
                }
            }
            return;
        }
        if own.flow != Flow::On {
            return self.type_through(own_id(window), bytes);
        }
        // These keys stop and start the display itself.
        for part in bytes.split_inclusive(|key| matches!(key, 17 | 19)) {
            let (text, stop) = match part.split_last() {
                Some((&key @ (17 | 19), text)) => (text, Some(key)),
                _ => (part, None),
            };
            if !text.is_empty() {
                self.type_through(own_id(window), text);
            }
            if let (Some(key), Some(display)) = (stop, self.displays.get_mut(&id)) {
                (display.held, display.dirty) = (key == 19, true);
            }
        }
    }

    fn type_through(&mut self, id: Id, bytes: &[u8]) {
        if let Some(window) = self.windows.get_mut(&id) {
            window.echoes = true;
        }
        if !self.type_to_exec(id, bytes) {
            self.write_window(id, bytes);
        }
    }

    /// Bytes for the program of a window: keys, pastes, and answers of the terminal.
    pub fn write_window(&mut self, id: Id, bytes: &[u8]) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        let bytes = window.encoding.write(bytes);
        // A line may not be open yet.
        let Some(program) = &mut window.program else {
            if window.line.is_some() {
                window.typed.keep(&bytes);
            }
            return;
        };
        window.typed.write(program, &bytes);
        window
            .typed
            .watch(program, &mut self.poller, WINDOW | u64::from(id));
    }

    pub fn flush_window(&mut self, id: Id) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        let Some(program) = &mut window.program else {
            return;
        };
        window.typed.flush(program);
        window
            .typed
            .watch(program, &mut self.poller, WINDOW | u64::from(id));
    }

    /// Read what a program wrote. The answer is whether the window is still there.
    pub fn read_window(&mut self, id: Id) -> bool {
        let mut buffer = std::mem::take(&mut self.buffer);
        buffer.resize(1 << 16, 0);
        let read = |window: &mut Window| {
            // Beside a filter, only the first read is sure not to wait.
            let careful = window.typed.careful;
            window.program.as_mut().map(|program| {
                if careful {
                    program::read_once(program, &mut buffer)
                } else {
                    program::read(program, &mut buffer)
                }
            })
        };
        let Some((used, there)) = self.windows.get_mut(&id).and_then(read) else {
            self.buffer = buffer;
            return false;
        };
        if used > 0 {
            self.feed_window(id, &buffer[..used]);
        }
        self.buffer = buffer;
        // Nobody has the terminal open: the program ends, or runs on without it. A line has no program to wait for.
        if !there && self.windows.get(&id).is_some_and(|window| window.is_line) {
            self.program_ended(id);
            return self.windows.contains_key(&id);
        }
        if !there {
            if let Some(program) = self
                .windows
                .get(&id)
                .and_then(|window| window.program.as_ref())
            {
                let _ = self.poller.remove(program.as_fd());
            }
        }
        self.windows.contains_key(&id)
    }

    /// What a program wrote, for the terminal of its window.
    pub fn feed_window(&mut self, id: Id, bytes: &[u8]) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        if window.log.is_some() {
            self.write_log(id, bytes);
        }
        if self.windows.get(&id).is_some_and(|window| {
            window
                .exec
                .as_ref()
                .is_some_and(|exec| exec.feeds.is_some())
        }) {
            self.copy_to_exec(id, bytes);
        }
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        let mut notices = Vec::new();
        let recoded = window.reader.read(window.encoding, bytes);
        let follows = window.auto_title.is_some();
        for part in recoded.split_inclusive(|&byte| byte == b'\n' && follows) {
            // The prompt comes with an empty title, and the command is on its line until that ends.
            if window.awaits > 0 && part.contains(&b'\n') {
                window.vt.feed(&part[..part.len() - 1]);
                notices.append(&mut window.vt.notices());
                window.find_command();
                window.vt.feed(b"\n");
            } else {
                for part in part.chunks(512) {
                    window.vt.feed(part);
                    window.history.drain(&mut window.vt);
                }
            }
            let new = window.vt.notices();
            if window.auto_title.is_some()
                && new
                    .iter()
                    .any(|notice| matches!(notice, Notice::Name(name) if name.is_empty()))
            {
                window.awaits = 1;
            }
            notices.extend(new);
        }
        window.history.drain(&mut window.vt);
        let mut rang = false;
        notices.retain(|notice| *notice != Notice::Bell || !std::mem::replace(&mut rang, true));
        let replies: Vec<u8> = window.vt.replies.drain(..).collect();
        window.heard = Instant::now();
        let echoes = std::mem::take(&mut window.echoes);
        if !replies.is_empty() {
            self.write_window(id, &replies);
        }
        for notice in notices {
            self.heed(id, notice);
        }
        self.redraw_window(id);
        // The echo of a key, and the first that a program writes, do not wait for the next frame.
        if echoes {
            for display in self
                .displays
                .values_mut()
                .filter(|display| display.layout.shows(id))
            {
                (display.busy, display.draw_due) = (false, false);
            }
        }
        let seen = self.showing(id).next().is_some();
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        if !seen && window.monitor && !window.active {
            window.active = true;
            let message = self.settings.activity.clone();
            self.announce(id, &message);
            self.redraw_all();
        }
        if !seen {
            self.watch_silence(id);
        }
    }

    /// Tell all displays that do not show a window something about it.
    fn announce(&mut self, id: Id, message: &str) {
        if message.is_empty() {
            return;
        }
        let format = message.replace(['\x07', '~'], "");
        let others: Vec<Id> = self
            .displays
            .values()
            .filter(|display| !display.ending && !display.layout.shows(id))
            .map(|display| display.id)
            .collect();
        for display in others {
            if message.contains(['\x07', '~']) {
                if let Some(display) = self.displays.get_mut(&display) {
                    display.offer(b"\x07");
                }
            }
            let user = self
                .displays
                .get(&display)
                .map_or(0, |display| display.user);
            let text = self.expand_text(
                Place {
                    user: Some(user),
                    ..Place::of(Some(id))
                },
                &format,
            );
            self.tell(display, &text);
        }
    }

    fn ring_bell(&mut self, id: Id, visible: bool) {
        let shown: Vec<Id> = self.showing(id).map(|display| display.id).collect();
        for display in &shown {
            if visible || self.settings.vbell {
                self.flash(*display);
            } else if let Some(display) = self.displays.get_mut(display) {
                display.offer(b"\x07");
            }
        }
        if visible {
            return;
        }
        if let Some(window) = self.windows.get_mut(&id).filter(|_| shown.is_empty()) {
            window.bell = true;
            self.redraw_all();
        }
        let message = self.settings.bell_msg.clone();
        self.announce(id, &message);
    }

    /// A bell to be seen.
    pub fn flash(&mut self, id: Id) {
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        if let Some(flash) = display
            .terminal
            .entry
            .as_ref()
            .and_then(|entry| entry.text("flash"))
            .map(<[u8]>::to_vec)
        {
            display.offer(&without_delays(&flash));
        } else {
            let message = self.settings.vbell_msg.clone();
            self.tell(id, &message);
        }
    }

    /// Do what a program asked of its terminal.
    fn heed(&mut self, id: Id, notice: Notice) {
        let Some(window) = self.windows.get(&id) else {
            return;
        };
        // What it says to those who look at it is for those who may see it.
        let shown: Vec<Id> = self
            .showing(id)
            .filter(|display| self.may_see(display.user, window))
            .map(|display| display.id)
            .collect();
        match notice {
            Notice::Bell => self.ring_bell(id, false),
            Notice::Flash => self.ring_bell(id, true),
            Notice::Title(title) => {
                if let Some(window) = self.windows.get_mut(&id) {
                    window.hstatus = cleaned(&title);
                }
                self.redraw_all();
            }
            Notice::Name(name) => {
                let Some(window) = self
                    .windows
                    .get_mut(&id)
                    .filter(|window| window.dynamic_title)
                else {
                    return;
                };
                if !name.is_empty() {
                    window.title = cleaned(&name);
                } else if let Some((_, shell)) = &window.auto_title {
                    window.title.clone_from(shell);
                }
                self.redraw_all();
            }
            Notice::Message(message) => {
                for display in shown {
                    self.tell(display, &cleaned(&message));
                }
            }
            Notice::Global(message) => self.tell_all(&cleaned(&message)),
            Notice::Outside(bytes) => {
                for display in shown {
                    if let Some(display) = self.displays.get_mut(&display) {
                        display.offer(&bytes);
                    }
                }
            }
            Notice::Command(line) => {
                // Text from anywhere could have it, and so it needs the consent of the owner.
                let Some(user) = self.users.iter().position(|user| user.name == ":window:") else {
                    return;
                };
                let context = Context {
                    display: shown.first().copied(),
                    window: Some(id),
                    user,
                    ..Context::default()
                };
                self.run_line(&context, &text::from_bytes(&line[..line.len().min(1024)]));
            }
            _ => {}
        }
    }

    /// Watch a window that nobody looks at, from its last output on.
    pub fn watch_silence(&mut self, id: Id) {
        let Some(window) = self.windows.get(&id).filter(|window| window.quiet == 0) else {
            return;
        };
        let Some(seconds) = window.silence else {
            return;
        };
        let number = self.counted();
        if let Some(window) = self.windows.get_mut(&id) {
            window.quiet = number;
        }
        self.after(
            Duration::from_secs(seconds.into()),
            Timer::Silence(id, number),
        );
    }

    pub fn silence_over(&mut self, id: Id, number: u64) {
        let seen = self.showing(id).next().is_some();
        let Some(window) = self
            .windows
            .get_mut(&id)
            .filter(|window| window.quiet == number)
        else {
            return;
        };
        let Some(seconds) = window.silence else {
            window.quiet = 0;
            return;
        };
        let rest = Duration::from_secs(seconds.into()).saturating_sub(window.heard.elapsed());
        if !rest.is_zero() {
            return self.after(rest, Timer::Silence(id, number));
        }
        window.quiet = 0;
        if seen {
            return;
        }
        window.silent = true;
        self.announce(id, &format!("Window %n: silence for {seconds} seconds"));
        self.redraw_all();
    }

    /// Give a window text as if it was typed, slowly if it asks for that.
    pub fn paste(&mut self, id: Id, bytes: &[u8]) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        if window.slowpaste == 0 {
            return self.write_window(id, bytes);
        }
        window.paste.extend(bytes);
        if !std::mem::replace(&mut window.paste_due, true) {
            self.paste_more(id);
        }
    }

    pub fn paste_more(&mut self, id: Id) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        let Some(byte) = window.paste.pop_front() else {
            window.paste_due = false;
            return;
        };
        // A character of UTF-8 is not cut.
        let mut next = vec![byte];
        while next.len() < 4 && byte >= 0xc0 {
            match window.paste.front() {
                Some(&byte @ 0x80..0xc0) => {
                    next.push(byte);
                    window.paste.pop_front();
                }
                _ => break,
            }
        }
        let wait = Duration::from_millis(window.slowpaste);
        self.write_window(id, &next);
        self.after(wait, Timer::Paste(id));
    }

    /// Programs that ended.
    pub fn reap(&mut self) {
        while let Ok(Some((pid, end))) = bu_sys::shell::wait(-1, false, false) {
            if self.backtick_ended(pid) || self.exec_ended(pid) || self.blanker_ended(pid) {
                continue;
            }
            let Some(window) = self
                .windows
                .values_mut()
                .find(|window| window.pid == pid && window.program.is_some())
            else {
                continue;
            };
            window.ended = Some(end);
            let id = window.id;
            // What it wrote last may still be on its way.
            for _ in 0..1024 {
                let waits = self
                    .windows
                    .get(&id)
                    .and_then(|window| window.program.as_ref())
                    .is_some_and(|program| {
                        bu_sys::terminal::poll_inputs(&[program.as_fd()], 0)
                            .is_ok_and(|ready| ready == [true])
                    });
                if !waits || !self.read_window(id) {
                    break;
                }
            }
            self.program_ended(id);
        }
    }

    /// The program of a window is gone, and mostly the window with it.
    pub fn program_ended(&mut self, id: Id) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        let failed = window.ended.is_none_or(|end| !end.success());
        if self.settings.zombie.is_none() || self.settings.zombie_onerror && !failed {
            return self.close_window(id);
        }
        window.close(&mut self.poller);
        (window.is_zombie, window.pid) = (true, 0);
        let is_line = window.is_line;
        let how = match window.ended.map(|end| {
            (
                end.code(),
                std::os::unix::process::ExitStatusExt::signal(&end),
            )
        }) {
            Some((Some(0), _)) => "normally".to_owned(),
            Some((_, Some(signal))) => format!("with signal {signal}"),
            Some((Some(code), _)) => format!("with exit status {code}"),
            _ => "with exit status 1".to_owned(),
        };
        let date = self.time_text(bu_mux::now(), "%a %b %e %H:%M:%S %Y");
        if let Some(window) = self.windows.get_mut(&id) {
            let (x, y) = window.vt.cursor();
            window.vt.feed(
                format!(
                    "{}=== Command {} ({date}) ===",
                    if x > 0 || y == 0 { "\r\n" } else { "" },
                    if is_line {
                        "detached from window".to_owned()
                    } else {
                        format!("terminated {how}")
                    }
                )
                .as_bytes(),
            );
        }
        if self.settings.zombie_timeout > 0 {
            self.after(
                Duration::from_secs(self.settings.zombie_timeout),
                Timer::Zombie(id),
            );
        }
        self.redraw_window(id);
    }

    pub fn time_text(&self, seconds: i64, format: &str) -> String {
        bu_time::Timestamp::new(seconds, 0)
            .ok()
            .and_then(|time| {
                self.zone
                    .strftime(time, format.as_bytes(), &self.names)
                    .ok()
            })
            .map(|text| String::from_utf8_lossy(&text).into_owned())
            .unwrap_or_default()
    }

    /// Take a window away, with its program.
    pub fn close_window(&mut self, id: Id) {
        self.close_exec(id);
        self.close_log(id);
        let Some(mut window) = self.windows.remove(&id) else {
            return;
        };
        if let Some(program) = &window.program {
            // Its shell hears of it, and so does what runs in the foreground.
            for pid in [
                bu_sys::accounts::session::foreground_group(program.as_fd()).ok(),
                Some(window.pid),
            ]
            .into_iter()
            .flatten()
            .filter(|pid| *pid > 1 && !window.is_line)
            {
                let _ = bu_sys::signal::kill(-pid, bu_sys::signal::SIGHUP);
            }
        }
        window.close(&mut self.poller);
        for other in self
            .windows
            .values_mut()
            .filter(|other| other.group == Some(id))
        {
            other.group = window.group;
        }
        for other in [&mut self.current, &mut self.previous] {
            if *other == Some(id) {
                *other = None;
            }
        }
        for saved in self.layouts.iter_mut().flatten() {
            for shown in saved
                .windows
                .values_mut()
                .filter(|shown| **shown == Some(id))
            {
                *shown = None;
            }
        }
        let next = self.latest(|_| true);
        let after = self.latest(|window| Some(window.id) != next);
        let (mut changed, mut showed) = (Vec::new(), Vec::new());
        for display in self.displays.values_mut() {
            if display.other == Some(id) {
                display.other = None;
            }
            let shows: Vec<u32> = display
                .layout
                .regions
                .iter()
                .filter(|(_, region)| region.window == Some(id))
                .map(|(&id, _)| id)
                .collect();
            if !shows.is_empty() {
                showed.push(display.id);
            }
            for region in shows {
                let focus = region == display.layout.focus;
                let window =
                    display
                        .other
                        .take()
                        .filter(|_| focus)
                        .or(if focus { next } else { None });
                if let Some(region) = display.layout.regions.get_mut(&region) {
                    (region.window, region.left, region.top) = (window, 0, 0);
                    region.over.clear();
                }
                if focus {
                    display.other = if window == next { after } else { next };
                    changed.push(window);
                }
            }
        }
        for window in changed {
            let used = self.counted();
            if let Some(window) = self.window_mut(window) {
                (window.used, window.bell, window.active, window.silent) =
                    (used, false, false, false);
            }
            if window.is_some() {
                self.current = window;
            }
        }
        for display in showed {
            self.refit(display);
        }
        if self.current.is_none() {
            self.current = next;
        }
        self.redraw_all();
    }

    /// Start and stop the log of a window.
    pub fn start_log(&mut self, id: Id) -> Option<Result<String, String>> {
        let window = self.windows.get(&id)?;
        if window.log.is_some() {
            return None;
        }
        let name = self.expand_text(
            Place {
                file: true,
                ..Place::of(Some(id))
            },
            &self.settings.log_file,
        );
        let path =
            std::path::Path::new(&window.folder).join(bu_sys::os_string(text::to_bytes(&name)));
        let opened = Log::open(&name, &path);
        let window = self.windows.get_mut(&id)?;
        Some(match opened {
            Ok((log, new)) => {
                window.log = Some(log);
                self.go_on(id);
                self.redraw_all();
                Ok(format!(
                    "{} logfile \"{name}\".",
                    if new { "Creating" } else { "Appending to" }
                ))
            }
            Err(error) => Err(format!(
                "Error opening logfile \"{name}\": {}",
                bu_diag::file_error(&error)
            )),
        })
    }
}

fn own_id(window: Option<Id>) -> Id {
    window.unwrap_or_default()
}

/// A title of the form `search|name` follows the commands of a shell.
pub fn split_title(title: &str) -> (String, Option<(String, String)>) {
    let clean = |text: &str| text.replace(|c: char| c.is_control(), "");
    match title.split_once('|') {
        Some((prompt, name)) => (clean(name), Some((prompt.to_owned(), clean(name)))),
        None => (clean(title), None),
    }
}

impl Window {
    /// Whether the program lets its terminal stop at a key.
    pub fn stops(&self) -> bool {
        self.program.as_ref().is_some_and(|program| {
            bu_sys::terminal_attributes(program.as_fd())
                .is_ok_and(|modes| modes.c_iflag & bu_sys::terminal::iflag::IXON != 0)
        })
    }

    /// Give all that is shown to the scrollback, and show nothing.
    pub fn clear(&mut self) {
        self.vt.feed(b"\x1b[H\x1b[2J");
        self.history.drain(&mut self.vt);
    }

    /// A line of the shell is done: its command is the title now.
    fn find_command(&mut self) {
        let Some((prompt, shell)) = &self.auto_title else {
            self.awaits = 0;
            return;
        };
        let (w, _) = self.vt.size();
        let line: String = self
            .vt
            .row(self.vt.cursor().1)
            .iter()
            .take(w)
            .map(|cell| cell.display_char())
            .collect();
        let found = if self.awaits == 2 {
            line.split_whitespace().next().map(str::to_owned)
        } else {
            command_after(&line, prompt)
        };
        self.awaits = match &found {
            None => 0,
            Some(word) if self.awaits == 1 && word.starts_with(['!', '%', '^']) => 2,
            Some(_) => 0,
        };
        if self.awaits == 2 {
            return;
        }
        if let Some(word) = found.map(|word| without_controls(&word)) {
            self.title = if shell.ends_with(':') {
                format!("{shell}{word}")
            } else {
                word
            };
        }
    }
}

/// A text of a terminal's description without the waits in it, which no emulator needs.
fn without_delays(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut rest = text;
    while let Some((&byte, after)) = rest.split_first() {
        let delay = rest
            .starts_with(b"$<")
            .then(|| rest.iter().position(|byte| *byte == b'>'))
            .flatten();
        if let Some(end) = delay {
            rest = &rest[end + 1..];
        } else {
            out.push(byte);
            rest = after;
        }
    }
    out
}

/// The entry for a file: lines of 55 characters, but for a part that is longer.
pub fn termcap_file(names: &str, parts: &str) -> String {
    let mut out = format!("{names}\\\n\t:");
    let mut width = 0;
    for part in parts.split_inclusive(':') {
        if width > 0 && width + part.len() > 55 {
            out.push_str("\\\n\t:");
            width = 0;
        }
        out.push_str(part);
        width += part.len();
    }
    out + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_and_escapes() {
        for (pattern, name, fits) in [
            ("xterm*", "xterm-256color", true),
            ("*", "", true),
            ("vt?00", "vt100", true),
            ("vt", "vt100", false),
            ("*color*x", "acolorbxcx", true),
        ] {
            assert_eq!(glob(pattern, name), fits, "{pattern}");
        }
        assert_eq!(unescaped(r"\E[^G\072\n^?x"), b"\x1b[\x07:\n\x7fx");
    }

    #[test]
    fn a_title_follows_the_shell() {
        assert_eq!(
            split_title("$ |sh:"),
            ("sh:".to_owned(), Some(("$ ".to_owned(), "sh:".to_owned())))
        );
        assert_eq!(
            command_after("dir$ make -j4", "$ ").as_deref(),
            Some("make")
        );
        for line in ["dir$ ", "dir# make"] {
            assert_eq!(command_after(line, "$ "), None);
        }
    }
}
