//! The requests of groff(7).
use super::{
    input::{Item, Kind, Text, Tok},
    layout::{quantum, Env},
    locale,
    page::Diversion,
    Fault, Name, Node, Troff, HORIZONTAL,
};
use crate::hyphen;

/// Every request that does something here.
pub(crate) const REQUESTS: &[&str] = &[
    "asciify",
    "bd",
    "close",
    "cs",
    "devicem",
    "fschar",
    "fzoom",
    "hcode",
    "linetabs",
    "output",
    "psbb",
    "rfschar",
    "tkf",
    "trin",
    "trnt",
    "unformat",
    "vpt",
    "warn",
    "write",
    "writec",
    "writem",
    "ab",
    "ad",
    "af",
    "aln",
    "als",
    "am",
    "am1",
    "as",
    "as1",
    "blm",
    "boxa",
    "box",
    "bp",
    "br",
    "break",
    "brp",
    "c2",
    "cc",
    "ce",
    "cf",
    "cflags",
    "ch",
    "char",
    "chop",
    "color",
    "continue",
    "cu",
    "da",
    "defcolor",
    "device",
    "fam",
    "fchar",
    "fp",
    "fspecial",
    "kern",
    "lg",
    "ps",
    "pvs",
    "schar",
    "special",
    "sty",
    "uf",
    "de",
    "de1",
    "di",
    "do",
    "ds",
    "ds1",
    "dt",
    "ec",
    "el",
    "em",
    "eo",
    "ev",
    "evc",
    "ex",
    "fc",
    "fcolor",
    "fi",
    "fl",
    "ft",
    "ftr",
    "gcolor",
    "hc",
    "hla",
    "hlm",
    "hw",
    "hy",
    "hym",
    "hys",
    "ie",
    "if",
    "ig",
    "in",
    "it",
    "itc",
    "lc",
    "length",
    "lf",
    "ll",
    "ls",
    "lsm",
    "lt",
    "mc",
    "mk",
    "mso",
    "msoquiet",
    "na",
    "ne",
    "nf",
    "nh",
    "nm",
    "nn",
    "nop",
    "nr",
    "ns",
    "nx",
    "open",
    "opena",
    "os",
    "pc",
    "pi",
    "pl",
    "pn",
    "po",
    "pso",
    "rchar",
    "return",
    "rj",
    "rm",
    "rn",
    "rnn",
    "rr",
    "rs",
    "rt",
    "shift",
    "so",
    "soquiet",
    "sp",
    "ss",
    "stringdown",
    "stringup",
    "substring",
    "sv",
    "sy",
    "ta",
    "tc",
    "ti",
    "tl",
    "tm",
    "tm1",
    "tmc",
    "tr",
    "trf",
    "ul",
    "vs",
    "wh",
    "while",
];

/// Requests for what a terminal cannot show or this formatter need not do.
pub(crate) const IGNORED: &[&str] = &[
    "backtrace",
    "brnl",
    "brpnl",
    "cp",
    "hpf",
    "hpfa",
    "hpfcode",
    "pev",
    "pm",
    "pnr",
    "ptr",
    "sizes",
    "spreadwarn",
    "troff",
    "warnscale",
];

impl Troff<'_> {
    /// Process input until it ends.
    pub(crate) fn run(&mut self) {
        let mut start = true;
        let mut continued = false;
        while self.fault.is_none() {
            if start {
                self.touched = false;
                // What the last line kept counts too.
                if !self.pay(0) {
                    return;
                }
            }
            self.next();
            if start && self.touched {
                if self.tok == Tok::Space && !continued && self.leading_spaces() {
                    continue;
                }
            } else if start {
                match self.tok {
                    Tok::Eof => return,
                    // `\\.` hides a dot only while a macro is being defined.
                    Tok::Char(c) | Tok::Quoted(c)
                        if c == self.env.control || c == self.env.control_no_break =>
                    {
                        self.breaks = c == self.env.control;
                        self.control_line();
                        continue;
                    }
                    Tok::Left => {
                        self.opened();
                        continue;
                    }
                    Tok::Right => {}
                    Tok::Loop => {
                        self.test_loop();
                        continue;
                    }
                    Tok::Vertical(n) => {
                        self.break_line(false);
                        self.space(n);
                        continue;
                    }
                    Tok::Newline if !continued => {
                        self.blank_line();
                        continue;
                    }
                    Tok::Space if !continued => {
                        if self.leading_spaces() {
                            continue;
                        }
                    }
                    _ => self.start_page(),
                }
            }
            start = false;
            match self.tok {
                Tok::Eof => {
                    self.end_input_line();
                    return;
                }
                Tok::Newline => {
                    continued = self.env.partial.interrupted;
                    self.end_input_line();
                    start = true;
                }
                Tok::Loop => self.test_loop(),
                Tok::Space => {
                    if self.env.partial.spread {
                        self.env.partial.spread = false;
                        self.break_line(true);
                    } else {
                        self.add();
                        if self.env.partial.pending == 1 {
                            self.fill();
                        }
                    }
                }
                _ => self.add(),
            }
        }
    }

    fn blank_line(&mut self) {
        if let Some(name) = self.blank_macro.clone() {
            return self.spring(&name);
        }
        self.break_line(false);
        if !self.top.no_space {
            self.space(self.env.spacing);
        }
    }

    /// Spaces at the start of a line break the text before it and are kept.
    /// Returns whether the line had nothing else.
    fn leading_spaces(&mut self) -> bool {
        let mut count = 1;
        self.next();
        while self.tok == Tok::Space {
            count += 1;
            self.next();
        }
        if self.tok == Tok::Newline {
            self.blank_line();
            return true;
        }
        self.set_register("lsn", count);
        self.set_register("lss", count * self.env.space);
        if let Some(name) = self.space_macro.clone() {
            self.spring(&name);
        } else {
            // mdoc lets them follow a tag.
            let tagged = matches!(self.env.partial.nodes.last(), Some(Node::Motion(_)));
            if !(tagged && self.mdoc.is_some() || self.in_link()) {
                self.break_line(false);
            }
            self.append(Node::Motion(count * self.env.space));
        }
        if self.mdoc.is_none() {
            self.env.partial.start = self.env.partial.width;
        }
        false
    }

    /// `\{` was read: the block's text starts after its line.
    fn opened(&mut self) {
        if self.peek_is('\n') {
            self.raw();
        }
    }

    pub(crate) fn skip_spaces(&mut self) {
        while matches!(self.tok, Tok::Space | Tok::Tab) {
            self.next();
        }
    }

    pub(crate) fn ended(&self) -> bool {
        matches!(self.tok, Tok::Newline | Tok::Eof)
    }

    /// Read a name or other word that starts at `self.tok`.
    pub(crate) fn word(&mut self) -> String {
        self.skip_spaces();
        self.bare_word()
    }

    fn bare_word(&mut self) -> String {
        let mut name = String::new();
        while let Tok::Char(c) | Tok::Quoted(c) = self.tok {
            name.push(c);
            if !self.hold {
                self.plain_run(|c| c > ' ', |c| name.push(c));
            }
            self.next();
        }
        name
    }

    fn skip_line(&mut self) {
        if !self.ended() {
            self.copy_line();
            self.tok = Tok::Newline;
        }
    }

    /// The rest of the line as text in copy mode.
    fn rest(&mut self) -> Vec<Item> {
        if self.ended() {
            return vec![];
        }
        let value = self.copy_value();
        self.tok = Tok::Newline;
        value
    }

    pub(crate) fn rest_text(&mut self) -> String {
        plain(&self.rest())
    }

    /// Run the request or macro on a control line.
    fn control_line(&mut self) {
        self.next();
        self.skip_spaces();
        self.dispatch();
    }

    fn dispatch(&mut self) {
        let name = self.bare_word();
        // tbl(1) of this project leaves a terminal's tables to this formatter.
        if name == "TS" && self.settings.tables
            || name == "tbl*set" && self.dev.tty && !self.is_web()
        {
            if !self.ended() {
                self.arguments();
            }
            return self.table();
        }
        match self.names.get(&name) {
            Some(&Name::Object(index)) => {
                let body = self.objects[index].clone();
                let args = if self.ended() {
                    vec![]
                } else {
                    self.arguments()
                };
                self.push(body, Kind::Macro, &name, Some(args));
            }
            Some(&Name::Request(request)) => self.request(request),
            Some(&Name::Mdoc(name)) => {
                let args = if self.ended() {
                    vec![]
                } else {
                    self.arguments()
                };
                self.mdoc_macro(name, &args);
            }
            Some(&Name::Man(request)) => {
                let args = if self.ended() {
                    vec![]
                } else {
                    self.arguments()
                };
                self.man_macro(request, &args);
            }
            None => {
                let start: String = name.chars().take(2).collect();
                let joined = name.chars().count() > 2 && self.names.contains_key(&start);
                if joined && self.warnings.has("space") {
                    if self.unknown.insert(format!("mac {name}")) {
                        let about = format!("(possibly missing space after '{start}')");
                        self.warn("space", &format!("macro '{name}' not defined {about}"));
                    }
                } else if !name.is_empty() {
                    self.warn_undefined("mac", "macro", &name);
                }
                self.skip_line();
            }
        }
    }

    fn brk(&mut self) {
        if self.breaks {
            self.break_line(false);
        }
    }

    /// An optional number, relative to `old` when it has a sign.
    fn optional(&mut self, scale: char, old: i64) -> Option<i64> {
        self.skip_spaces();
        if self.ended() {
            return None;
        }
        self.number_from(scale, Some(old))
    }

    fn count(&mut self) -> i64 {
        self.skip_spaces();
        if self.ended() {
            1
        } else {
            self.number('u').unwrap_or(1)
        }
    }

    fn request(&mut self, name: &str) {
        // A trap that the break before one of these springs runs after the request.
        let waits = matches!(name, "sp" | "fi" | "nf" | "in" | "ti" | "ce" | "rj" | "po");
        if waits && self.deferred.is_none() {
            self.deferred = Some(Vec::new());
            self.perform(name);
            self.skip_line();
            for name in self.deferred.take().unwrap_or_default().iter().rev() {
                self.spring(name);
            }
            return;
        }
        self.perform(name);
        if !self.hold {
            self.skip_line();
        }
    }

    /// An optional distance in the steps of a device. One relative to `old` is rounded
    /// before it is added.
    fn distance(&mut self, scale: char, old: i64, unit: i64) -> Option<i64> {
        self.skip_spaces();
        let relative = matches!(self.tok, Tok::Char('+' | '-'));
        let new = self.optional(scale, old)?;
        Some(if relative {
            old + quantum(new - old, unit)
        } else {
            quantum(new, unit)
        })
    }

    /// `.nr`
    fn assign(&mut self) {
        let Some(name) = self.identifier() else {
            return;
        };
        self.skip_spaces();
        if self.ended() {
            return self.warn("missing", "numeric expression missing");
        }
        let old = self.value(&name);
        if let Some(value) = self.number_from('u', Some(old)) {
            self.set_register(&name, value);
            if let Some(step) = self.optional('u', 0) {
                self.set_step(&name, step);
            }
        }
    }

    fn perform(&mut self, name: &str) {
        if name == "nr" {
            return self.assign();
        }
        // Most requests in a text are these, and leave the characters as they are.
        if !matches!(
            name,
            "" | "br" | "sp" | "ti" | "in" | "ne" | "ft" | "ps" | "ds" | "if" | "ie" | "el"
        ) {
            self.ready.forget();
            if self.lacks_argument(name) {
                return;
            }
        }
        match name {
            "" => (),
            "br" if self.in_link() => self.break_link(),
            "br" => self.brk(),
            "brp" => self.break_line(true),
            "fl" => self.brk(),
            "sp" => {
                self.brk();
                self.skip_spaces();
                self.origin = self.position_now();
                let n = if self.ended() { None } else { self.number('v') };
                self.origin = 0;
                if !self.top.no_space {
                    self.space(quantum(n.unwrap_or(self.env.spacing), self.dev.vert));
                }
            }
            "bp" => {
                self.brk();
                let page = self.optional('u', self.page_number);
                if !self.top.started {
                    self.page_number = page.unwrap_or(self.page_number);
                    self.start_page();
                } else if page.is_some() || !self.top.no_space {
                    self.next_page = page.or(self.next_page);
                    self.eject();
                }
            }
            "pn" => {
                if let Some(n) = self.optional('u', self.page_number) {
                    self.next_page = Some(n);
                }
            }
            "pl" => {
                let old = self.top.length;
                let new = self.optional('v', old).unwrap_or(11 * self.dev.inch);
                self.top.length = quantum(new, self.dev.vert).max(self.dev.vert);
            }
            "po" => {
                self.brk();
                if let Some(n) = self.distance('m', self.top.offset, self.dev.hor) {
                    self.top.offset = n.max(0);
                }
            }
            "ne" => {
                let n = self.optional('v', 0).unwrap_or(self.env.spacing);
                self.start_page();
                let room = self.to_trap();
                if room < n {
                    self.space(room);
                    self.top.truncated = room - n;
                    self.top.needed = n;
                }
            }
            "sv" => {
                let n = self.optional('v', 0).unwrap_or(self.env.spacing);
                if self.to_trap() >= n {
                    self.space(n);
                } else {
                    self.saved_space = n;
                }
            }
            "os" => {
                let n = std::mem::take(&mut self.saved_space);
                if n > 0 {
                    self.space(n);
                }
            }
            "ns" => self.top.no_space = true,
            "rs" => self.top.no_space = false,
            "mk" => {
                let name = self.word();
                let at = self.value(".d");
                if name.is_empty() {
                    match self.diversions.last_mut() {
                        Some(d) => d.mark = at,
                        None => self.mark = at,
                    }
                } else {
                    self.set_register(&name, at);
                }
            }
            "rt" => {
                let at = self.position_now();
                let mark = self.diversions.last().map_or(self.mark, |d| d.mark);
                let target = self.optional('v', at).unwrap_or(mark);
                if target < at {
                    self.space(target - at);
                }
            }
            "fi" | "nf" => {
                self.brk();
                self.env.fill = name == "fi";
            }
            "ad" => {
                self.skip_spaces();
                if let Tok::Char(c) = self.tok {
                    let (alignment, on) = match c {
                        '0' | 'l' => ('l', true),
                        '1' | 'b' | 'n' => ('b', true),
                        '2' => ('c', false),
                        '3' | 'c' => ('c', true),
                        '4' => ('r', false),
                        '5' | 'r' => ('r', true),
                        _ => return,
                    };
                    self.env.alignment = alignment;
                    self.env.adjust = on;
                } else {
                    // `.ad` alone sets both edges again after `.ad l`.
                    if self.env.alignment == 'l' {
                        self.env.alignment = 'b';
                    }
                    self.env.adjust = true;
                }
            }
            "na" => self.env.adjust = false,
            "ce" | "rj" => {
                self.brk();
                let n = self.count().max(0);
                (self.env.center, self.env.right) = if name == "ce" { (n, 0) } else { (0, n) };
            }
            "in" => {
                self.brk();
                self.skip_spaces();
                let old = self.env.indent;
                let new = if self.ended() {
                    Some(self.env.previous_indent)
                } else {
                    // Without a sensible distance it is like none.
                    let new = self.distance('m', old, self.dev.hor);
                    new.or(Some(self.env.previous_indent))
                };
                if let Some(new) = new {
                    self.env.previous_indent = old;
                    self.env.indent = new.max(0);
                    self.env.temporary = None;
                }
            }
            "ti" => {
                self.brk();
                if let Some(n) = self.distance('m', self.env.indent, self.dev.hor) {
                    self.env.temporary = Some(n.max(0));
                }
            }
            "ll" => {
                let old = self.env.length;
                let new = self.distance('m', old, self.dev.hor);
                let new = new.unwrap_or(self.env.previous_length);
                self.env.previous_length = old;
                self.env.length = new.max(self.dev.hor);
            }
            "lt" => {
                let old = self.env.title_length;
                let new = self.distance('m', old, self.dev.hor);
                let new = new.unwrap_or(self.env.previous_title_length);
                self.env.previous_title_length = old;
                self.env.title_length = new.max(0);
            }
            "vs" => {
                let old = self.env.spacing;
                let new = self.optional('p', old).unwrap_or(self.env.previous_spacing);
                self.env.previous_spacing = old;
                self.env.spacing = quantum(new, self.dev.vert).max(self.dev.vert);
            }
            "pvs" => {
                let old = self.env.after;
                let new = self.optional('p', old).unwrap_or(self.env.previous_after);
                self.env.previous_after = old;
                self.env.after = quantum(new, self.dev.vert).max(0);
            }
            "ps" => {
                let old = self.env.size;
                let new = self.optional('z', old).unwrap_or(self.env.previous_size);
                self.set_size(new);
            }
            "fam" => {
                let name = self.word();
                self.set_family(&name);
            }
            "defcolor" => self.define_color(),
            "kern" => self.kerning = self.count() != 0,
            "lg" => self.ligatures = self.count() != 0,
            "uf" => {
                let name = self.word();
                if !name.is_empty() {
                    self.underline_font = name;
                }
            }
            "fp" | "sty" if self.dev.tty => (),
            "fp" => {
                let at = self.optional('u', 0);
                let (id, file) = (self.word(), self.word());
                let from = if file.is_empty() { &id } else { &file };
                let number = super::faces::find(from);
                match (at.and_then(|at| usize::try_from(at).ok()), number) {
                    (Some(at), Some(number)) => {
                        self.mount(at, super::look::Mount::Face(id.as_str().into(), number));
                    }
                    (Some(_), None) => {
                        self.warn("font", &format!("cannot load font '{from}' for mounting"));
                    }
                    _ => (),
                }
            }
            "sty" => {
                let at = self
                    .optional('u', 0)
                    .and_then(|at| usize::try_from(at).ok());
                let style = self.word();
                if let Some(at) = at.filter(|_| !style.is_empty()) {
                    self.mount(at, super::look::Mount::Style(style.as_str().into()));
                }
            }
            "special" => self.fallbacks.special = self.words(),
            "fspecial" => {
                let font = self.word();
                let others = self.words();
                self.fallbacks.own.insert(font, others);
            }
            "device" => {
                let command = self.rest_text();
                if let Some(node) = self.device_command(&command) {
                    self.append(node);
                }
            }
            "ls" => {
                let old = self.env.line_spacing;
                let new = self
                    .optional('u', old)
                    .unwrap_or(self.env.previous_line_spacing);
                self.env.previous_line_spacing = old;
                self.env.line_spacing = new.max(1);
            }
            "ss" => {
                if let Some(n) = self.optional('u', 0) {
                    if !self.dev.tty {
                        self.env.word_space = n.max(0);
                        self.env.sentence_space = self.optional('u', 0).unwrap_or(n).max(0);
                        return self.settle();
                    }
                    let size = |n: i64| quantum(n * HORIZONTAL / 12, HORIZONTAL).max(0);
                    self.env.space = size(n);
                    self.env.sentence = size(self.optional('u', 0).unwrap_or(n));
                }
            }
            "ft" => {
                let name = self.word();
                self.select_font(&name);
            }
            "ftr" => {
                let (name, other) = (self.word(), self.word());
                if name.is_empty() || name.bytes().all(|b| b.is_ascii_digit()) {
                    return;
                }
                if other.is_empty() {
                    self.font_names.remove(&name);
                } else {
                    self.font_names.insert(name, other);
                }
            }
            "ul" | "cu" => {
                self.env.underline = self.count().max(0);
                self.env.continuous = name == "cu";
                self.settle();
                let shown = !self.dev.tty || self.settings.intermediate && !self.is_web();
                if name == "cu" && shown && self.env.underline > 0 {
                    let style = self.env.style();
                    self.append(Node::Underline(true, style));
                }
            }
            "gcolor" | "fcolor" => {
                let color = self.word();
                self.select_color(&color, name == "fcolor");
            }
            "color" => self.colors = self.count() != 0,
            "hy" => self.env.hyphenation = self.optional('u', 0).unwrap_or(1),
            "nh" => self.env.hyphenation = 0,
            "hla" => self.env.hyphen_language = self.word(),
            "hlm" => self.env.hyphen_limit = self.optional('u', 0).unwrap_or(-1),
            // The margins within which a line may stay short have no effect
            // on the reference's adjusted lines.
            "hym" | "hys" => {
                let n = self.optional('m', 0).unwrap_or(0);
                self.set_register(if name == "hym" { ".hym" } else { ".hys" }, n);
            }
            "hc" => self.env.hyphen_char = self.character_argument(),
            "hw" => {
                for word in self.rest_text().split_whitespace() {
                    let (letters, positions) = hyphen::marked(word);
                    self.hyphen_words.insert(letters, positions);
                }
            }
            "ta" => self.set_tabs(),
            "tc" => self.env.tab_glyph = self.glyph_argument(),
            "lc" => self.env.leader_glyph = self.glyph_argument(),
            "mc" => {
                self.skip_spaces();
                if self.ended() {
                    self.env.margin_ends = !self.env.margin_shown;
                    if self.env.margin_shown {
                        self.env.margin = None;
                    }
                } else {
                    (self.env.margin_ends, self.env.margin_shown) = (false, false);
                    let glyph = self.glyph_argument();
                    let usual = if self.dev.tty {
                        HORIZONTAL
                    } else {
                        10 * self.dev.inch / 72
                    };
                    let distance = self.optional('m', 0).unwrap_or(usual);
                    self.env.margin = glyph.map(|g| (vec![g], distance));
                }
            }
            "nm" => {
                let old = self.env.next_number;
                self.env.numbering = self.optional('u', old).map(|n| n.max(0));
                if let Some(next) = self.env.numbering {
                    self.env.next_number = next;
                    self.set_register("ln", next);
                    let step = self.optional_plain();
                    self.env.number_step = step.unwrap_or(self.env.number_step).max(1);
                    let space = self.optional_plain();
                    self.env.number_space = space.unwrap_or(self.env.number_space);
                    let indent = self.optional_plain();
                    self.env.number_indent = indent.unwrap_or(self.env.number_indent);
                }
            }
            "nn" => self.env.unnumbered = self.count(),
            "cc" => self.env.control = self.character_argument().unwrap_or('.'),
            "c2" => self.env.control_no_break = self.character_argument().unwrap_or('\''),
            "ec" => {
                // The argument may be the current escape character.
                self.escape = Some('\\');
                if self.tok == Tok::Space {
                    match self.raw() {
                        Some(Item::Char('\n')) => self.tok = Tok::Newline,
                        Some(Item::Char(c)) => self.escape = Some(c),
                        _ => (),
                    }
                }
            }
            "eo" => self.escape = None,
            "tr" | "trin" | "trnt" => self.translate(),
            "cs" | "tkf" | "bd" | "fzoom" => self.tune(name),
            "vpt" => self.trapless = self.count() == 0,
            "linetabs" => self.line_tabs = self.count() != 0,
            "warn" => match self.optional_plain() {
                Some(number) => self.warnings.set_number(number),
                None => self.warnings = super::Warnings::default(),
            },
            "psbb" => self.bounding_box(),
            "output" => {
                let text = self.rest_text();
                self.raw_output(&text);
            }
            "asciify" | "unformat" => {
                let key = self.word();
                self.undo_format(&key, name == "asciify");
            }
            "hcode" => loop {
                let Some(from) = self.character_argument() else {
                    break;
                };
                self.next();
                let Some(to) = self.character_argument() else {
                    break;
                };
                self.next();
                self.hyphen_codes.insert(from, to);
            },
            "devicem" => {
                let key = self.word();
                if let Some(body) = self.object(&key) {
                    let node = self.device_command(&device_text(&plain(&body)));
                    if let Some(node) = node {
                        self.append(node);
                    }
                }
            }
            "write" | "writec" | "writem" => self.write_request(name),
            "close" => self.close_stream(),
            "fschar" | "rfschar" => {
                let font = self.word();
                self.skip_spaces();
                let key = match std::mem::replace(&mut self.tok, Tok::Dummy) {
                    Tok::Special(name) => name,
                    Tok::Char(c) => c.to_string(),
                    other => {
                        self.tok = other;
                        return;
                    }
                };
                self.next();
                if name == "fschar" {
                    let value = self.rest();
                    self.fallbacks.fonts.insert((font, key), value);
                } else {
                    self.fallbacks.fonts.remove(&(font, key));
                }
            }
            "cflags" => {
                if let Some(flags) = self.optional('u', 0) {
                    while !self.ended() {
                        if let Some(Node::Glyph(g)) = self.glyph_argument() {
                            self.flags.insert(g.code, flags);
                        }
                    }
                }
            }
            "char" | "rchar" | "fchar" | "schar" => {
                self.skip_spaces();
                let key = match std::mem::replace(&mut self.tok, Tok::Dummy) {
                    Tok::Special(name) => name,
                    Tok::Char(c) => c.to_string(),
                    other => {
                        self.tok = other;
                        return;
                    }
                };
                if name == "rchar" {
                    self.characters.remove(&key);
                    self.fallbacks.first.remove(&key);
                    self.fallbacks.last.remove(&key);
                } else {
                    self.next();
                    let value = self.rest();
                    match name {
                        "char" => &mut self.characters,
                        "fchar" => &mut self.fallbacks.first,
                        _ => &mut self.fallbacks.last,
                    }
                    .insert(key, value);
                }
            }
            "af" => {
                let name = self.word();
                let format = self.word();
                if format.is_empty() {
                    return self.warn("missing", "missing register format");
                }
                self.set_format(&name, &format);
            }
            "rr" => {
                let name = self.word();
                self.register_names.remove(&name);
            }
            "rnn" => {
                let (old, Some(new)) = (self.word(), self.identifier()) else {
                    return;
                };
                if let Some(index) = self.register_names.remove(&old) {
                    self.register_names.insert(new, index);
                }
            }
            "aln" => {
                let (new, Some(old)) = (self.word(), self.identifier()) else {
                    return;
                };
                self.alias_register(&new, &old);
            }
            "ds" | "ds1" | "as" | "as1" => {
                let Some(key) = self.identifier() else {
                    return;
                };
                let value = self.rest();
                if name.starts_with('d') {
                    self.define(&key, value);
                } else {
                    self.extend(&key, value);
                }
            }
            "de" | "de1" | "am" | "am1" => {
                let key = self.word();
                let end = self.word();
                self.skip_line();
                let body = self.definition(&end, Some(&key));
                if name.starts_with('d') {
                    self.define(&key, body);
                } else {
                    self.extend(&key, body);
                }
                self.call_end(&end);
            }
            "ig" => {
                let end = self.word();
                self.skip_line();
                self.definition(&end, None);
                self.call_end(&end);
            }
            "rm" => {
                while !self.ended() {
                    let name = self.word();
                    if name.is_empty() {
                        break;
                    }
                    self.names.remove(&name);
                }
            }
            "rn" => {
                let (old, Some(new)) = (self.word(), self.identifier()) else {
                    return;
                };
                if let Some(value) = self.names.remove(&old) {
                    self.names.insert(new, value);
                }
            }
            "als" => {
                let (new, Some(old)) = (self.word(), self.identifier()) else {
                    return;
                };
                if let Some(&value) = self.names.get(&old) {
                    self.names.insert(new, value);
                }
            }
            "chop" => {
                let name = self.word();
                self.edit(&name, |value| {
                    value.pop();
                });
            }
            "stringup" | "stringdown" => {
                let up = name == "stringup";
                let key = self.word();
                self.edit(&key, |value| {
                    for item in value {
                        if let Item::Char(c) = item {
                            *c = if up {
                                c.to_ascii_uppercase()
                            } else {
                                c.to_ascii_lowercase()
                            };
                        }
                    }
                });
            }
            "substring" => {
                let name = self.word();
                let from = self.optional_plain().unwrap_or(0);
                let to = self.optional_plain().unwrap_or(-1);
                self.edit(&name, |value| {
                    let len = value.len() as i64;
                    let place = |n: i64| if n < 0 { len + n } else { n };
                    let (mut a, mut b) = (place(from), place(to));
                    if a > b {
                        (a, b) = (b, a);
                    }
                    let (a, b) = (a.clamp(0, len), (b + 1).clamp(0, len));
                    *value = value[a as usize..b as usize].to_vec();
                });
            }
            "length" => {
                let name = self.word();
                let value = self.rest();
                self.set_register(&name, value.len() as i64);
            }
            "di" | "da" | "box" | "boxa" => {
                let key = self.word();
                if key.is_empty() {
                    if self.diversions.is_empty() {
                        self.warn("di", "diversion stack underflow");
                    }
                    return self.end_diversion();
                }
                let items = if name.ends_with('a') {
                    self.object(&key).map_or(vec![], |v| v.to_vec())
                } else {
                    vec![]
                };
                let outside = name
                    .starts_with("box")
                    .then(|| std::mem::take(&mut self.env.partial));
                self.diversions.push(Diversion {
                    name: key,
                    items,
                    position: 0,
                    width: 0,
                    trap: None,
                    outside,
                    mark: 0,
                    no_space: std::mem::take(&mut self.top.no_space),
                });
            }
            "dt" if self.diversions.is_empty() && self.ended() => {
                self.say("error: can't clear diversion trap when no current diversion");
            }
            "dt" => {
                let at = self.optional('v', 0);
                let name = self.word();
                if let Some(d) = self.diversions.last_mut() {
                    d.trap = at.filter(|_| !name.is_empty()).map(|at| (at, name));
                }
            }
            "wh" => {
                if let Some(at) = self.optional_plain_scaled('v') {
                    let name = self.word();
                    self.top.traps.retain(|(place, _)| *place != at);
                    if !name.is_empty() {
                        self.top.traps.push((at, name));
                    }
                }
            }
            "ch" => {
                let name = self.word();
                let at = self.optional_plain_scaled('v');
                match (at, self.top.traps.iter().position(|(_, n)| *n == name)) {
                    (Some(at), Some(i)) => self.top.traps[i].0 = at,
                    (None, Some(i)) => {
                        self.top.traps.remove(i);
                    }
                    _ => (),
                }
            }
            "it" | "itc" => {
                let n = self.optional('u', 0);
                let macro_name = self.word();
                self.env.input_trap = n
                    .filter(|n| *n > 0 && !macro_name.is_empty())
                    .map(|n| (n, macro_name, name == "itc"));
            }
            "em" => self.end_macro = self.optional_name(),
            "blm" => self.blank_macro = self.optional_name(),
            "lsm" => self.space_macro = self.optional_name(),
            "ev" => {
                let name = self.word();
                let next = if name.is_empty() {
                    match self.env_stack.pop() {
                        Some(name) => name,
                        None => return self.say("error: environment stack underflow"),
                    }
                } else {
                    self.env_stack.push(self.env_name.clone());
                    name
                };
                let device = self.settings.device;
                let env = self.envs.remove(&next).unwrap_or_else(|| Env::new(device));
                let old = std::mem::replace(&mut self.env, env);
                let old_name = std::mem::replace(&mut self.env_name, next);
                self.envs.insert(old_name, old);
                self.settle();
            }
            "evc" => {
                let name = self.word();
                if name.is_empty() {
                    self.say("error: no environment specified to copy from");
                }
                if let Some(env) = self.envs.get(&name) {
                    let partial = std::mem::take(&mut self.env.partial);
                    self.env = env.clone();
                    self.env.partial = partial;
                }
            }
            "tl" => self.title_line(),
            "pc" => self.page_char = self.character_argument(),
            "fc" => {
                self.field = self.character_argument().map(|delimiter| {
                    self.next();
                    (delimiter, self.character_argument().unwrap_or(' '))
                });
            }
            "if" | "ie" => {
                self.skip_spaces();
                if self.ended() {
                    self.warn("missing", "numeric expression missing");
                }
                let value = self.condition();
                if name == "ie" {
                    self.conditions.push(value);
                }
                self.choose(value);
            }
            "el" => {
                let before = self.conditions.pop();
                if before.is_none() {
                    self.warn("el", "unbalanced 'el' request");
                }
                let value = before == Some(false);
                self.choose(value);
            }
            "while" => {
                if !self.ended() {
                    let mut items = vec![Item::Loop];
                    items.append(&mut self.block());
                    self.tok = Tok::Newline;
                    self.push(Text::from(items), Kind::Loop, "", None);
                }
            }
            "break" | "continue" => {
                self.skip_line();
                self.leave_loop(name == "break");
            }
            "return" if !self.frames.iter().any(|f| f.kind == Kind::Macro) => (),
            "return" => {
                self.skip_line();
                while self.frames.len() > self.floor {
                    if self.frames.pop().is_some_and(|f| f.kind == Kind::Macro) {
                        break;
                    }
                }
            }
            "shift" => {
                let n = self.count().max(0) as usize;
                self.skip_line();
                if let Some(args) = self.frames.iter_mut().rev().find_map(|f| f.args.as_mut()) {
                    args.drain(..n.min(args.len()));
                }
            }
            "nop" => self.resume(),
            "do" => {
                self.skip_spaces();
                self.dispatch();
            }
            "so" | "mso" | "soquiet" | "msoquiet" => {
                let file = self.rest_text();
                if file.is_empty() {
                    return self.warn("missing", "missing identifier");
                }
                self.include(&file, name);
            }
            "cf" | "trf" => {
                let file = self.rest_text();
                self.brk();
                match self.read_file(&file) {
                    Ok(data) if self.settings.intermediate => {
                        let text = String::from_utf8_lossy(&data);
                        self.raw_output(text.strip_suffix('\n').unwrap_or(&text));
                    }
                    Ok(data) => {
                        for line in String::from_utf8_lossy(&data).lines() {
                            let nodes = line.chars().filter_map(|c| self.character(c)).collect();
                            self.output(nodes);
                        }
                    }
                    Err(e) => self.cannot_open(&file, &e),
                }
            }
            "nx" => {
                let file = self.word();
                if file.is_empty() {
                    self.frames.clear();
                    return;
                }
                match self.read_file(&file) {
                    Ok(data) => {
                        self.frames.clear();
                        self.push_file(&String::from_utf8_lossy(&data), &file);
                    }
                    Err(e) => self.cannot_open(&file, &e),
                }
            }
            "ex" => {
                self.frames.clear();
                self.fault = Some(Fault::Finished);
            }
            "lf" => {
                let line = self.optional('u', 0);
                let name = self.word();
                self.skip_line();
                if let Some(line) = line {
                    self.renumber(line.max(0) as usize, name);
                }
            }
            "tm" | "tm1" | "tmc" => {
                let message = self.rest_text();
                let end = if name == "tmc" { "" } else { "\n" };
                let _ = write!(self.err, "{message}{end}");
            }
            "ab" => {
                let message = self.rest_text();
                if !message.is_empty() {
                    let _ = writeln!(self.err, "{message}");
                }
                self.fault = Some(Fault::Failed);
            }
            // These run commands or write files.
            _ => self.unsafe_request(name),
        }
    }

    /// The rest of the line's words.
    fn words(&mut self) -> Vec<String> {
        std::iter::from_fn(|| Some(self.word()).filter(|word| !word.is_empty())).collect()
    }

    fn optional_plain(&mut self) -> Option<i64> {
        self.optional_plain_scaled('u')
    }

    /// An optional number whose sign is its own.
    fn optional_plain_scaled(&mut self, scale: char) -> Option<i64> {
        self.skip_spaces();
        if self.ended() {
            None
        } else {
            self.number(scale)
        }
    }

    fn optional_name(&mut self) -> Option<String> {
        Some(self.word()).filter(|n| !n.is_empty())
    }

    fn character_argument(&mut self) -> Option<char> {
        self.skip_spaces();
        match self.tok {
            Tok::Char(c) | Tok::Quoted(c) => Some(c),
            _ => None,
        }
    }

    /// The character at `self.tok` as it would print.
    fn glyph_argument(&mut self) -> Option<Node> {
        self.skip_spaces();
        let node = match &self.tok {
            &Tok::Char(c) | &Tok::Quoted(c) => self.character(c),
            Tok::Special(name) => {
                let name = name.clone();
                self.special(&name)
            }
            _ => None,
        };
        if !self.ended() {
            self.next();
        }
        node
    }

    fn set_tabs(&mut self) {
        let (mut stops, mut repeat) = (Vec::new(), Vec::new());
        let mut repeating = false;
        let mut last = 0;
        loop {
            self.skip_spaces();
            if self.ended() {
                break;
            }
            if self.tok == Tok::Char('T') {
                repeating = true;
                last = 0;
                self.next();
                continue;
            }
            let Some(at) = self.number_from('m', Some(last)) else {
                break;
            };
            last = quantum(at, self.dev.hor);
            let kind = match self.tok {
                Tok::Char(c @ ('L' | 'R' | 'C')) => {
                    self.next();
                    c
                }
                _ => 'L',
            };
            if repeating { &mut repeat } else { &mut stops }.push((last, kind));
        }
        self.env.tabs.stops = stops;
        self.env.tabs.repeat = repeat;
    }

    fn translate(&mut self) {
        self.skip_spaces();
        while !self.ended() {
            let from = std::mem::replace(&mut self.tok, Tok::Dummy);
            self.next();
            let to = if self.ended() {
                Tok::Space
            } else {
                let to = self.tok.clone();
                self.next();
                to
            };
            let key = match from {
                Tok::Char(c) | Tok::Quoted(c) => c.to_string(),
                Tok::Special(name) => format!("\\{name}"),
                _ => continue,
            };
            let same = matches!(&to, Tok::Char(c) if c.to_string() == key);
            if same {
                self.translations.remove(&key);
            } else {
                self.translations.insert(key, to);
            }
        }
    }

    /// Append to a string or macro.
    fn extend(&mut self, name: &str, mut value: Vec<Item>) {
        let mut whole = self.object(name).map_or(vec![], |v| v.to_vec());
        whole.append(&mut value);
        self.define(name, whole);
    }

    fn edit(&mut self, name: &str, change: impl FnOnce(&mut Vec<Item>)) {
        if let Some(value) = self.object(name) {
            let mut value = value.to_vec();
            change(&mut value);
            self.define(name, value);
        }
    }

    /// The name that a request needs next.
    fn identifier(&mut self) -> Option<String> {
        let name = self.optional_name();
        if name.is_none() {
            self.warn("missing", "missing identifier");
        }
        name
    }

    /// Whether a request stands without the argument that it can't do anything without.
    fn lacks_argument(&mut self, name: &str) -> bool {
        let what = match name {
            "de" | "de1" | "am" | "am1" | "as" | "as1" | "ds1" | "rn" | "als" | "aln" | "af"
            | "length" | "substring" | "chop" | "rnn" | "ch" | "stringup" | "stringdown"
            | "asciify" | "unformat" | "close" | "write" | "writem" | "hla" | "defcolor" => {
                "missing identifier"
            }
            "char" | "fchar" | "schar" => "missing ordinary or special character",
            "wh" | "cflags" | "sty" | "fp" => "numeric expression missing",
            _ => return false,
        };
        self.skip_spaces();
        if self.ended() {
            self.warn("missing", what);
        }
        self.ended()
    }

    /// Read lines up to `..`, or to a call of `end`: the body of the macro `of`, or
    /// lines to leave out.
    fn definition(&mut self, end: &str, of: Option<&str>) -> Vec<Item> {
        let place = self.whereabouts();
        let mut body = Vec::new();
        let mut start = 0;
        let end = if end.is_empty() { "." } else { end };
        loop {
            let item = if of.is_some() {
                self.copy().map(|(item, _)| item)
            } else {
                self.raw()
            };
            let Some(item) = item else {
                body.truncate(start);
                let what = of.map_or("ignoring input lines".into(), |name| {
                    format!("defining macro '{name}'")
                });
                let _ = writeln!(self.err, "troff:{place}error: end of file while {what}");
                break;
            };
            let newline = item == Item::Char('\n');
            body.push(item);
            if newline {
                let line = plain(&body[start..]);
                let mut words = line
                    .strip_prefix('.')
                    .unwrap_or_default()
                    .split_whitespace();
                if words.next() == Some(end) {
                    body.truncate(start);
                    break;
                }
                start = body.len();
            }
        }
        self.tok = Tok::Newline;
        body
    }

    fn call_end(&mut self, end: &str) {
        if !end.is_empty() && self.names.contains_key(end) {
            self.push_str(format!("{}{end}\n", self.env.control));
        }
    }

    fn title_line(&mut self) {
        self.skip_spaces();
        if self.ended() {
            return;
        }
        let (open, level) = (self.tok.clone(), self.level);
        self.in_title = true;
        let mut parts = Vec::new();
        for _ in 0..3 {
            parts.push(if self.ended() && !parts.is_empty() {
                vec![]
            } else {
                self.nodes_until(&open, level)
            });
        }
        self.in_title = false;
        self.skip_line();
        let [left, center, right] = <[Vec<Node>; 3]>::try_from(parts).unwrap();
        self.title(left, center, right);
    }

    /// Evaluate a condition that starts at `self.tok`.
    fn condition(&mut self) -> bool {
        let mut negated = false;
        while self.tok == Tok::Char('!') {
            negated = !negated;
            self.next();
        }
        let value = match self.tok {
            Tok::Char(c @ ('o' | 'e' | 'n' | 't' | 'v')) => {
                self.next();
                match c {
                    'o' => self.page_number % 2 != 0,
                    'e' => self.page_number % 2 == 0,
                    'n' => self.dev.tty && !self.is_web(),
                    't' => !self.dev.tty || self.is_web(),
                    _ => false,
                }
            }
            Tok::Char(c @ ('r' | 'd' | 'F' | 'S' | 'm')) => {
                self.next();
                let name = self.word();
                match c {
                    'r' => self.has_register(&name),
                    'd' => self.names.contains_key(&name),
                    'F' if self.dev.tty => ["R", "B", "I", "BI"].contains(&name.as_str()),
                    'F' => super::faces::find(&name).is_some(),
                    'S' => ["R", "B", "I", "BI"].contains(&name.as_str()),
                    'm' => name == "default" || self.palette.find(&name).is_some(),
                    _ => false,
                }
            }
            Tok::Char('c') => {
                self.next();
                self.skip_spaces();
                let known = match &self.tok {
                    Tok::Char(_) | Tok::Quoted(_) => true,
                    Tok::Special(name) if self.characters.contains_key(name) => true,
                    Tok::Special(name) if self.dev.tty => self.lookup(name).is_some(),
                    Tok::Special(name) => {
                        let name = name.clone();
                        self.typeset(&name).is_some() || self.composed(&name).is_some()
                    }
                    _ => false,
                };
                if !self.ended() {
                    self.next();
                }
                known
            }
            Tok::Newline | Tok::Eof => false,
            Tok::Char('0'..='9' | '.' | '(' | '-' | '+' | '|') => {
                self.number('u').is_some_and(|n| n > 0)
            }
            _ => {
                let (open, level) = (self.tok.clone(), self.level);
                let first = self.nodes_until(&open, level);
                if self.ended() {
                    false
                } else {
                    let second = self.nodes_until(&open, level);
                    if !self.ended() {
                        self.next();
                    }
                    first == second
                }
            }
        };
        value != negated
    }

    /// Go on with the rest of a conditional's line, or skip it.
    fn choose(&mut self, value: bool) {
        // With nothing at all after a false condition, the next line is what
        // depends on it.
        let bare = self.tok == Tok::Newline;
        if value {
            self.resume();
        } else if bare {
            self.skip_block(false);
        } else if !self.ended() {
            // The escapes in what is skipped have no effect, not even that of `\\!`, which
            // would take the line.
            self.skip_block(self.tok == Tok::Left);
            self.tok = Tok::Newline;
        }
    }

    /// Process the rest of the line as if it started there.
    fn resume(&mut self) {
        self.skip_spaces();
        if self.tok == Tok::Left {
            self.opened();
            while self.peek_is(' ') {
                self.raw();
            }
            self.tok = Tok::Newline;
        } else {
            self.hold = true;
        }
    }

    fn skip_block(&mut self, open: bool) {
        let mut depth = i32::from(open);
        while let Some(item) = self.raw() {
            let Item::Char(c) = item else {
                continue;
            };
            if Some(c) == self.escape {
                match self.raw() {
                    Some(Item::Char('{')) => depth += 1,
                    Some(Item::Char('}')) => depth -= 1,
                    _ => (),
                }
            } else if c == '\n' && depth <= 0 {
                break;
            }
        }
    }

    fn test_loop(&mut self) {
        self.next();
        self.skip_spaces();
        if self.condition() {
            self.choose(true);
        } else {
            self.leave_loop(true);
        }
    }

    fn leave_loop(&mut self, all: bool) {
        while self.frames.len() > self.floor {
            if self.frames.last().is_some_and(|f| f.kind == Kind::Loop) {
                if all {
                    self.frames.pop();
                } else {
                    self.rewind();
                }
                break;
            }
            self.frames.pop();
        }
        self.tok = Tok::Newline;
    }

    fn include(&mut self, file: &str, request: &str) {
        // Pages ask for these, whose work is done here or is not needed.
        const BUILT_IN: [&str; 5] = [
            "an.tmac",
            "man.tmac",
            "an-ext.tmac",
            "pic.tmac",
            "tty-char.tmac",
        ];
        if request.starts_with('m') && BUILT_IN.contains(&file) {
            return;
        }
        if request.starts_with('m') && file == "www.tmac" && self.man.is_some() {
            return self.load_www();
        }
        let locale = file.strip_suffix(".tmac").and_then(locale::named);
        if let Some(locale) = locale.filter(|_| request.starts_with('m')) {
            return self.set_locale(locale);
        }
        match self.read_file(file) {
            Ok(data) => self.push_file(&String::from_utf8_lossy(&data), file),
            Err(e) if request == "so" => self.cannot_open(file, &e),
            Err(e) if request == "mso" => {
                let reason = bu_diag::file_error(&e);
                self.warn("file", &format!("can't open macro file '{file}': {reason}"));
            }
            Err(_) => (),
        }
    }

    /// A file that the document names. For a manual page, which may be anyone's,
    /// it has to be a regular file.
    fn read_file(&self, file: &str) -> std::io::Result<Vec<u8>> {
        let found = self.found(file);
        if self.settings.man || self.settings.mandoc {
            crate::regular(&found)?;
        }
        self.settings.reach.read(&found, &[])
    }

    fn cannot_open(&mut self, file: &str, error: &std::io::Error) {
        let reason = bu_diag::file_error(error);
        self.say(&format!("error: can't open '{file}': {reason}"));
    }

    /// `\!`: text for the diversion that is not to be interpreted yet.
    pub(crate) fn transparent(&mut self, line: Vec<Item>) {
        if let Some(d) = self.diversions.last_mut() {
            d.items.extend(line);
            d.items.push(Item::Char('\n'));
        } else {
            self.raw_output(&plain(&line));
        }
    }
}

/// A command for the driver that has more than one line.
pub(crate) fn device_text(text: &str) -> String {
    let text = text.strip_suffix('\n').unwrap_or(text);
    text.replace('\n', "\n+") + "\n+"
}

/// The characters of stored text.
pub(crate) fn plain(items: &[Item]) -> String {
    items
        .iter()
        .map(|item| match item {
            Item::Char(c) => c.to_string(),
            Item::Node(node) => match &**node {
                Node::Glyph(g) => g.text.to_string(),
                _ => String::new(),
            },
            _ => String::new(),
        })
        .collect()
}
