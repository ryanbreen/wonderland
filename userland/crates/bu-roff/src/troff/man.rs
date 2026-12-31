//! The macros of man(7) and groff_man(7).
use super::{
    input::{text, Item, Text},
    layout::{quantum, width, Env, Tabs},
    request::plain,
    Device, Font, Name, Node, Troff, HORIZONTAL, POINT, VERTICAL,
};

pub(crate) const MACROS: &[&str] = &[
    "TH", "SH", "SS", "P", "PP", "LP", "TP", "TQ", "IP", "HP", "RS", "RE", "PD", "B", "I", "SM",
    "SB", "BR", "BI", "IB", "IR", "RB", "RI", "EX", "EE", "UR", "UE", "MT", "ME", "MR", "SY", "OP",
    "YS", "AT", "UC", "DT", "TS", "TE", "an-next", "an-tag", "an-head", "an-top", "an-foot",
];

/// What to do at the end of the next line of text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Next {
    Roman,
    Tag,
    Heading,
}

#[derive(Clone, Debug, Default)]
struct Title {
    name: Vec<Node>,
    section: Vec<Node>,
    date: Vec<Node>,
    source: Vec<Node>,
    manual: Vec<Node>,
    /// Whether the page uses mdoc's macros.
    mdoc: bool,
    /// The outline has the page.
    marked: bool,
}

/// The words of a title, without anything else of it.
fn words_of(nodes: &[Node]) -> String {
    let mut out = String::new();
    for node in nodes {
        match node {
            Node::Glyph(glyph) => match crate::character(&glyph.text) {
                Some(text) => out += &text,
                None => out += &glyph.text,
            },
            Node::Space { .. } => out.push(' '),
            Node::Group(nodes) | Node::Over(nodes, _) => out += &words_of(nodes),
            _ => (),
        }
    }
    out
}

#[derive(Debug)]
pub(crate) struct Man {
    /// How many places the outline has.
    bookmarks: usize,
    title: Option<Title>,
    /// The title of the page after this one, when pages are divided.
    next_title: Option<Title>,
    /// One long page, as opposed to pages with a header and a footer each.
    pub(crate) continuous: bool,
    /// How far text stands from the headings, and subheadings from those.
    indent: i64,
    heading: i64,
    title_length: i64,
    /// The left edge of the text, and the width of tags.
    margin: i64,
    tag: i64,
    /// An en and a line of the text, which a terminal has one of each for.
    en: i64,
    vee: i64,
    /// The size of the text and of section headings, for typesetters.
    size: i64,
    heading_size: i64,
    /// How far above the end of a page its footer starts.
    footer: i64,
    outer: Vec<(i64, i64)>,
    /// The space before a paragraph.
    next: Vec<Next>,
    /// Filling and adjustment outside a tag, which is always filled and never
    /// adjusted.
    fill: bool,
    adjust: bool,
    /// How text is aligned until a page says otherwise, and after each tag.
    alignment: char,
    /// What the register HY said, in place of the language's own setting.
    pub(crate) hyphenation: Option<i64>,
    /// A heading is being read.
    in_heading: bool,
    /// `.HP` was used, after which the next tag leaves two columns free.
    hanging: bool,
    /// Adjustment and hyphenation outside `.SY`.
    synopsis: Option<(bool, i64)>,
    /// `.UR`'s address, how many characters were read before it, and where in the
    /// line its text starts.
    link: Option<(Text, u64, usize)>,
}

fn join(parts: &[&[Item]]) -> Vec<Item> {
    parts.concat()
}

pub(crate) fn strip_spaces(env: &mut Env) {
    while matches!(
        env.partial.nodes.last(),
        Some(Node::Space { breaks: true, .. })
    ) {
        let node = env.partial.nodes.pop().unwrap();
        env.partial.width -= node.width();
    }
}

impl Troff<'_> {
    /// Set up the man macros. The registers LL, LT, IN, SN, and HY, and the
    /// string AD, are read here, so they come from the command line.
    pub(crate) fn load_man(&mut self) {
        let set = |troff: &Self, name: &str, default: i64| {
            if troff.register_names.contains_key(name) {
                troff.number_of(name)
            } else {
                default
            }
        };
        let (tty, inch) = (self.dev.tty, self.dev.inch);
        let en = if tty { HORIZONTAL } else { self.en() };
        let (hor, vert) = (self.dev.hor, self.dev.vert);
        // The sizes of the text and of headings, and the distance of lines.
        let (size, heading_size, vee) = match set(self, "S", 10) {
            _ if tty => (0, 0, VERTICAL),
            11 => (10_950, 12_000, 13_600),
            12 => (12_000, 14_400, 14_500),
            _ => (10_000, 10_950, 12_000),
        };
        let length = set(self, "LL", if tty { 78 * en } else { inch * 13 / 2 }).max(hor);
        let indent = quantum(set(self, "IN", if tty { 7 * en } else { en * 36 / 5 }), hor);
        let title_length = set(self, "LT", length);
        let space = if tty { VERTICAL } else { vee * 2 / 5 };
        let mut footer = set(self, "FT", -inch / 2);
        if footer >= 0 {
            footer = -inch / 2;
        }
        let mut man = Man {
            bookmarks: 0,
            title: None,
            next_title: None,
            continuous: set(self, "cR", i64::from(tty)) != 0 || self.is_web(),
            indent,
            heading: quantum(set(self, "SN", 3 * en), hor),
            title_length,
            margin: 0,
            tag: indent,
            en,
            vee,
            size,
            heading_size,
            footer: -footer,
            outer: vec![],
            next: vec![],
            fill: true,
            adjust: true,
            alignment: 'b',
            hyphenation: self
                .register_names
                .contains_key("HY")
                .then(|| self.number_of("HY")),
            in_heading: false,
            hanging: false,
            synopsis: None,
            link: None,
        };
        let alignment = self.object("AD").and_then(|v| plain(&v).chars().next());
        man.alignment = alignment.filter(|c| "lrc".contains(*c)).unwrap_or('b');
        if man.continuous {
            self.define("bp", vec![]);
        }
        // Pages read these settings, and change hyphenation by them.
        for (name, value) in [
            ("HY", 1),
            ("IN", indent),
            ("SN", man.heading),
            ("LL", length),
            ("LT", title_length),
            ("cR", i64::from(man.continuous)),
            ("mS", vert.max(1)),
            ("PD", space),
            ("U", i64::from(tty)),
            ("P", 1),
            ("C", 0),
        ] {
            if !self.register_names.contains_key(name) {
                self.set_register(name, value);
            }
        }
        for (name, value) in [("AD", "b"), ("HF", "B"), ("MF", "I")] {
            if self.object(name).is_none() {
                self.define(name, text(value));
            }
        }
        self.man_strings();
        self.man = Some(man);
    }

    fn man_strings(&mut self) {
        for (name, value) in [
            ("R", "\\[rg]"),
            ("Tm", "\\[tm]"),
            ("lq", "\\[lq]"),
            ("rq", "\\[rq]"),
            ("S", ""),
        ] {
            self.define(name, text(value));
        }
    }

    /// Give the text the settings of a manual page, once there is a title.
    fn man_layout(&mut self) {
        let length = self.number_of("LL").max(HORIZONTAL);
        let hyphenation = self.title_hyphenation();
        let man = self.man.as_ref().expect("the man macros are loaded");
        self.env.length = length;
        self.env.previous_length = length;
        self.env.title_length = man.title_length;
        self.env.hyphenation = hyphenation;
        self.env.alignment = man.alignment;
        self.env.tabs = Tabs {
            stops: vec![],
            repeat: vec![(self.dev.inch / 2, 'L')],
        };
        self.body_type();
    }

    /// The size of the text and the distance of its lines, on a typesetter.
    fn body_type(&mut self) {
        let Some((size, vee)) = self.man.as_ref().map(|man| (man.size, man.vee)) else {
            return;
        };
        if !self.dev.tty {
            self.set_size(size);
            self.env.spacing = vee;
        }
    }

    /// The font that a string names, for headings or for the names of pages.
    fn named_font(&self, name: &str, usual: &str) -> String {
        let font = self
            .object(name)
            .map(|v| plain(&v))
            .filter(|v| !v.is_empty());
        font.unwrap_or_else(|| usual.into())
    }

    /// Text in the font of names of pages, with the corrections of an italic one.
    fn topic(&self, name: &[Item]) -> Vec<Item> {
        let font = self.named_font("MF", "I");
        match font.ends_with('I') {
            true => join(&[&text(&format!("\\,\\f[{font}]")), name, &text("\\/\\f[R]")]),
            false => join(&[&text(&format!("\\f[{font}]")), name, &text("\\f[R]")]),
        }
    }

    pub(crate) fn realign(&mut self) {
        self.env.alignment = self.man_state().alignment;
        self.env.adjust = true;
    }

    fn man_state(&mut self) -> &mut Man {
        self.man.as_mut().expect("the man macros are loaded")
    }

    /// Have the line's text read next, ahead of the rest of the input.
    pub(crate) fn insert(&mut self, parts: &[&[Item]], then: &str) {
        let mut items = join(parts);
        items.push(Item::Char('\n'));
        if !then.is_empty() {
            items.extend(text(&format!("{}{then}\n", self.env.control)));
        }
        self.push_text(items);
    }

    fn after_line(&mut self, next: Next) {
        self.man_state().next.push(next);
        self.env.input_trap = Some((1, "an-next".into(), true));
    }

    pub(crate) fn roman(&mut self) {
        self.env.font = Font::ROMAN;
        self.env.previous_font = Font::ROMAN;
        if !self.dev.tty {
            self.settle();
        }
    }

    /// End a paragraph and forget what was to follow it.
    fn end_paragraph(&mut self) {
        let blank = self.env.partial.nodes.is_empty() && self.env.temporary.is_some();
        self.break_line(false);
        let man = self.man_state();
        let tagged = man.next.contains(&Next::Tag);
        man.next.clear();
        man.in_heading = false;
        let (fill, adjust) = (man.fill, man.adjust);
        let margin = man.margin;
        if tagged {
            self.env.fill = fill;
            self.env.adjust = adjust;
            // The space before a paragraph without a tag was its last.
            self.top.no_space |= blank;
        }
        self.env.input_trap = None;
        self.indent_to(margin);
        self.env.temporary = None;
        self.roman();
        self.body_type();
    }

    /// A margin left of the page is an indentation less than the last one.
    fn indent_to(&mut self, margin: i64) {
        let from = if margin < 0 { self.env.indent } else { 0 };
        self.env.indent = (from + margin).max(0);
    }

    pub(crate) fn paragraph_space(&mut self) {
        let space = quantum(self.number_of("PD"), self.dev.vert).max(0);
        self.space_once(space);
    }

    /// The space around mdoc's lists and displays, which a typesetter has less of
    /// between paragraphs.
    pub(crate) fn display_space(&mut self) {
        match self.dev.tty {
            true => self.paragraph_space(),
            false => {
                let vee = self.env.spacing;
                self.space_once(vee / 2);
            }
        }
    }

    /// Begin a new page, one long page aside, unless it has room for so many lines.
    pub(crate) fn lines_needed(&mut self, count: i64) {
        if self.man.as_ref().is_some_and(|man| !man.continuous) {
            // A line may not reach the end of the text.
            let need = count * self.env.spacing;
            let room = self.to_trap();
            if room <= need && self.top.started {
                self.space(room);
            }
        }
    }

    /// How wide so many columns are, which a typesetter has ens for.
    pub(crate) fn ens(&self, count: i64) -> i64 {
        count * self.man.as_ref().map_or(HORIZONTAL, |man| man.en)
    }

    fn space_once(&mut self, space: i64) {
        if !self.top.no_space {
            self.space(space);
        }
        self.top.no_space = true;
    }

    fn end_synopsis(&mut self) {
        if let Some((adjust, hyphenation)) = self.man_state().synopsis.take() {
            self.env.adjust = adjust;
            self.env.hyphenation = hyphenation;
        }
    }

    /// A tag's width from an argument, which later paragraphs keep.
    fn set_tag(&mut self, arg: Option<&Text>) {
        if let Some(arg) = arg.filter(|a| !a.is_empty()) {
            if let Some(n) = self.measure(&source(arg), 'n') {
                self.man_state().tag = n;
            }
        }
    }

    pub(crate) fn man_macro(&mut self, name: &str, args: &[Text]) {
        match name {
            "TH" => self.heading_line(args),
            "SH" | "SS" => {
                self.end_synopsis();
                // After `.TP` without a tag, the heading is the tag.
                let tagged = self.man_state().next.contains(&Next::Tag);
                self.end_paragraph();
                let man = self.man_state();
                man.outer.clear();
                man.margin = man.indent;
                man.tag = man.indent;
                man.hanging = false;
                let (margin, sub) = (man.margin, man.heading);
                self.env.fill = true;
                if self.has_outline() {
                    self.start_page();
                }
                self.paragraph_space();
                self.lines_needed(2);
                self.env.indent = margin;
                let mut from = if name == "SH" { 0 } else { sub };
                let (mut next, mut then) = (Next::Heading, "an-head");
                if tagged {
                    self.start_tag();
                    from += margin;
                    (next, then) = (Next::Tag, "an-tag");
                }
                self.env.temporary = Some(from);
                self.start_heading();
                if !tagged {
                    self.web_tag(if name == "SH" { "NH 1" } else { "NH 2" });
                }
                if name == "SH" && !self.dev.tty {
                    let size = self.man_state().heading_size;
                    self.set_size(size);
                }
                if args.is_empty() {
                    self.after_line(next);
                } else {
                    let words = args.join(&Item::Char(' '));
                    self.bookmark(&words, if name == "SH" { 2 } else { 3 });
                    self.insert(&[&text("\\&"), &words], then);
                }
            }
            "P" | "PP" | "LP" => {
                let tagged = self.man_state().next.contains(&Next::Tag);
                self.end_paragraph();
                let man = self.man_state();
                man.tag = man.indent;
                man.hanging = false;
                let margin = man.margin;
                self.paragraph_space();
                if tagged {
                    self.start_tag();
                    self.env.temporary = Some(2 * margin);
                    self.after_line(Next::Tag);
                }
            }
            "TP" | "TQ" => {
                self.end_paragraph();
                if name == "TP" {
                    self.set_tag(args.first());
                    self.paragraph_space();
                    self.lines_needed(2);
                }
                self.start_tag();
                self.after_line(Next::Tag);
            }
            "IP" => {
                self.end_paragraph();
                self.set_tag(args.get(1));
                self.paragraph_space();
                self.lines_needed(1 + i64::from(!args.is_empty()));
                match args.first() {
                    Some(tag) => {
                        self.start_tag();
                        self.man_state().next.push(Next::Tag);
                        self.insert(&[&text("\\&"), tag], "an-tag");
                    }
                    None => {
                        let man = self.man_state();
                        self.env.indent = man.margin + man.tag;
                    }
                }
            }
            "HP" => {
                // The reference has text without width on both sides of the
                // space, so a line of its own is above it unless text is.
                self.append(Node::Dummy);
                self.fill();
                self.end_paragraph();
                self.set_tag(args.first());
                self.paragraph_space();
                self.lines_needed(2);
                let man = self.man_state();
                man.hanging = true;
                let (margin, tag) = (man.margin, man.tag);
                self.env.indent = margin + tag;
                self.env.temporary = Some(margin);
                self.append(Node::Dummy);
            }
            "RS" => {
                self.break_line(false);
                let default = self.man_state().tag;
                let by = match args.first() {
                    Some(arg) => self.measure(&source(arg), 'n').unwrap_or(default),
                    None => default,
                };
                let man = self.man_state();
                man.outer.push((man.margin, man.tag));
                man.margin += by;
                man.tag = man.indent;
                let margin = man.margin;
                self.indent_to(margin);
            }
            "RE" => {
                self.break_line(false);
                let man = self.man_state();
                let level = match args.first().and_then(|a| plain(a).parse::<usize>().ok()) {
                    Some(level) => level.saturating_sub(1),
                    None => man.outer.len().saturating_sub(1),
                };
                if level < man.outer.len() {
                    (man.margin, man.tag) = man.outer[level];
                    man.outer.truncate(level);
                }
                self.env.indent = self.man_state().margin;
            }
            "PD" => {
                let usual = if self.dev.tty {
                    VERTICAL
                } else {
                    self.man_state().vee * 2 / 5
                };
                let space = match args.first() {
                    Some(arg) => self.measure(&source(arg), 'v').unwrap_or(usual),
                    None => usual,
                };
                self.set_register("PD", space);
            }
            "B" | "I" | "SB" | "SM" => {
                let font = match name {
                    "I" => "I",
                    "SM" => "",
                    _ => "B",
                };
                let small = !self.dev.tty && name.starts_with('S');
                if small {
                    // The space after the text is as small.
                    let size = self.env.size - POINT;
                    self.set_size(size);
                }
                if args.is_empty() {
                    if !font.is_empty() {
                        self.select_font(font);
                    }
                    if small || !font.is_empty() {
                        self.after_line(Next::Roman);
                    }
                } else {
                    let words = args.join(&Item::Char(' '));
                    let mut line = text("\\&");
                    let mut end = vec![];
                    if small {
                        self.after_line(Next::Roman);
                    }
                    if !font.is_empty() {
                        if font == "I" && !self.dev.tty {
                            line.extend(text("\\,"));
                        }
                        line.extend(text(&format!("\\f[{font}]")));
                        if font == "I" && !self.dev.tty {
                            end.extend(text("\\/"));
                        }
                        end.extend(text("\\f[R]"));
                    }
                    self.insert(&[&line, &words, &end], "");
                }
            }
            "BR" | "BI" | "IB" | "IR" | "RB" | "RI" => {
                if args.is_empty() {
                    return;
                }
                let mut line = text("\\&");
                // Slanted letters keep clear of upright ones.
                let corrected = !self.dev.tty && name.contains('I');
                for (i, arg) in args.iter().enumerate() {
                    let font = &name[i % 2..=i % 2];
                    if corrected && (i > 0 || font == "I") {
                        line.extend(text(if font == "I" { "\\," } else { "\\/" }));
                    }
                    line.extend(text(&format!("\\f[{font}]")));
                    line.extend(arg.iter().cloned());
                }
                if corrected && name[(args.len() - 1) % 2..].starts_with('I') {
                    line.extend(text("\\/"));
                }
                self.insert(&[&line, &text("\\f[R]")], "");
            }
            "EX" | "EE" => {
                self.break_line(false);
                self.env.fill = name == "EE";
                if !self.dev.tty {
                    // Its text is of one width.
                    self.set_family(if name == "EX" { "C" } else { "" });
                }
            }
            "UR" | "MT" => {
                let address = args.first().cloned().unwrap_or_else(|| vec![].into());
                if self.links() {
                    self.start_link(&if name == "UR" {
                        target(&address)
                    } else {
                        format!("mailto:{}", target(&address))
                    });
                }
                let count = self.characters_read;
                let start = self.env.partial.nodes.len();
                self.man_state().link = Some((address, count, start));
            }
            "UE" | "ME" => {
                let Some((address, before, start)) = self.man_state().link.take() else {
                    return;
                };
                let trail = args.first().map_or(&[][..], |a| a);
                let mut line = text("\\)");
                if !self.links() {
                    // The address stands after the text.
                    let mut line = vec![];
                    if self.characters_read != before {
                        strip_spaces(&mut self.env);
                        line = text("\\& ");
                    }
                    line.extend(text("\\[la]"));
                    line.extend(address.iter().cloned());
                    line.extend(text("\\[ra]"));
                    return self.insert(&[&line, trail], "");
                }
                if self.characters_read == before {
                    // The address is the text.
                    if !address.is_empty() {
                        line = address.to_vec();
                    }
                } else {
                    strip_spaces(&mut self.env);
                    self.settle_link(start);
                }
                self.insert(&[&line, &text("\\X'tty: link'"), trail], "");
            }
            "MR" => {
                let part = |i: usize| args.get(i).map_or(&[][..], |a| a);
                let page = target(part(0));
                let (mut link, mut end) = (String::new(), "");
                if self.dev.tty {
                    link = format!("\\X'tty: link man:{page}({})'", target(part(1)));
                    end = "\\X'tty: link'";
                }
                let name = self.topic(part(0));
                self.insert(
                    &[
                        &text("\\%"),
                        &text(&link),
                        &name,
                        &text("("),
                        part(1),
                        &text(")"),
                        &text(end),
                        part(2),
                    ],
                    "",
                );
            }
            "SY" => {
                self.end_paragraph();
                if self.man_state().synopsis.is_none() {
                    self.paragraph_space();
                    self.lines_needed(1);
                    let old = (self.env.adjust, self.env.hyphenation);
                    self.man_state().synopsis = Some(old);
                }
                self.env.adjust = false;
                self.env.hyphenation = 0;
                let Some(command) = args.first() else {
                    return;
                };
                let line = join(&[&text("\\&\\f[B]"), command, &text("\\f[R]")]);
                let wide = width(&self.nodes_of(&line)) + self.env.space;
                let margin = self.man_state().margin;
                self.env.indent = margin + wide;
                self.env.temporary = Some(margin);
                // A tag without an indent of its own takes that of the last.
                self.man_state().tag = wide;
                self.insert(&[&line], "");
            }
            "OP" => {
                let mut line = text("\\&[\\f[B]");
                line.extend(args.first().into_iter().flat_map(|a| a.iter().cloned()));
                line.extend(text("\\f[R]"));
                if let Some(value) = args.get(1) {
                    line.extend(text("\\ \\f[I]"));
                    line.extend(value.iter().cloned());
                    line.extend(text("\\/\\f[R]"));
                }
                self.insert(&[&line, &text("]")], "");
            }
            "YS" => {
                self.end_paragraph();
                self.end_synopsis();
            }
            "AT" | "UC" => {
                let arg = |i: usize| args.get(i).map(|a| plain(a)).unwrap_or_default();
                let system = match (name, arg(0).as_str()) {
                    ("AT", "4") => "System III".to_owned(),
                    ("AT", "5") if args.len() > 1 => format!("System V Release {}", arg(1)),
                    ("AT", "5") => "System V".to_owned(),
                    ("AT", _) => "7th Edition".to_owned(),
                    (_, "4") => "4th Berkeley Distribution".to_owned(),
                    (_, "5") => "4.2 Berkeley Distribution".to_owned(),
                    (_, "6") => "4.3 Berkeley Distribution".to_owned(),
                    (_, "7") => "4.4 Berkeley Distribution".to_owned(),
                    _ => "3rd Berkeley Distribution".to_owned(),
                };
                let system = self.nodes_of(&text(&system));
                if let Some(title) = &mut self.man_state().title {
                    title.source = system;
                }
            }
            "DT" => {
                self.env.tabs = Tabs {
                    stops: vec![],
                    repeat: vec![(self.dev.inch / 2, 'L')],
                }
            }
            "an-url" | "an-mto" | "LINKSTYLE" => self.www_macro(name, args),
            "an-next" => {
                let mut next = std::mem::take(&mut self.man_state().next);
                if next.contains(&Next::Roman) {
                    self.roman();
                    self.body_type();
                    next.retain(|n| *n != Next::Roman);
                }
                for step in next {
                    match step {
                        Next::Heading => self.end_heading(),
                        _ => self.end_tag(),
                    }
                }
            }
            "an-head" => {
                self.end_heading();
                if self.mdoc.is_some() {
                    self.env.indent = self.man_indent().0;
                }
            }
            "an-tag" => {
                self.man_state().next.clear();
                self.end_tag();
            }
            "an-top" => {
                let inch = self.dev.inch;
                self.space(if self.dev.tty { 3 * VERTICAL } else { inch / 2 });
                self.print_header();
                let more = if self.dev.tty {
                    2 * VERTICAL
                } else {
                    inch - self.top.position
                };
                self.space(more.max(0));
                self.top.no_space = true;
            }
            "an-foot" => {
                let place = self.top.length - self.man_state().footer - self.top.position;
                self.space(if self.dev.tty {
                    3 * VERTICAL
                } else {
                    place.max(0)
                });
                self.print_footer(true);
                let numbered = self.number_of("C") != 0;
                let first = self.number_of("P");
                let man = self.man_state();
                if let Some(next) = man.next_title.take() {
                    man.title = Some(next);
                    if !numbered && !self.dev.tty {
                        self.next_page = Some(first);
                    }
                }
                self.eject();
            }
            "TE" => {
                if !self.has_register("TW") && self.unknown.insert(".TE".into()) {
                    self.say_as(
                        "an.tmac",
                        "warning: tbl preprocessor failed, or it or soelim was not run; \
                         table(s) likely not rendered (TE macro called with TW register undefined)",
                    );
                }
            }
            _ => (),
        }
    }

    /// Whether links show only their text.
    fn links(&self) -> bool {
        self.dev.tty || self.settings.device != Device::Ps && self.number_of("U") != 0
    }

    fn start_link(&mut self, target: &str) {
        if !self.settings.terminal.overstrike {
            self.append(Node::Link(target.to_owned()));
        }
    }

    pub(crate) fn in_link(&self) -> bool {
        self.man.as_ref().is_some_and(|man| man.link.is_some())
    }

    /// Whether the tag of a paragraph is being read, which text can go beside.
    pub(crate) fn in_tag(&self) -> bool {
        let next = self.man.as_ref().and_then(|man| man.next.last());
        next == Some(&Next::Tag) && self.env.input_trap.is_some()
    }

    /// The left margin, which pages read as the register `an-margin`.
    pub(crate) fn margin(&self) -> Option<i64> {
        self.man.as_ref().map(|man| man.margin)
    }

    pub(crate) fn in_heading(&self) -> bool {
        self.man.as_ref().is_some_and(|man| man.in_heading)
    }

    fn end_heading(&mut self) {
        // The reference has more to print than the text, without width, and a
        // full line leaves that for a line of its own. Of the two spaces after
        // a sentence, the first counts.
        let trailing = match self.env.partial.nodes.last() {
            Some(Node::Space { width, .. }) => (*width).min(self.env.space),
            _ => 0,
        };
        let full = self.env.partial.width - trailing >= self.env.output_length();
        self.break_line(full);
        if full {
            self.output(vec![]);
        }
        self.man_state().in_heading = false;
        self.env.word_space = 12;
        self.roman();
        self.body_type();
        self.top.no_space = true;
    }

    fn start_tag(&mut self) {
        let fill = std::mem::replace(&mut self.env.fill, true);
        let adjust = std::mem::replace(&mut self.env.adjust, false);
        let man = self.man_state();
        man.fill = fill;
        man.adjust = adjust;
        let margin = man.margin;
        self.env.indent = margin;
        self.env.temporary = Some(margin);
    }

    /// Text goes beside a tag that leaves a column free, and else below it.
    fn end_tag(&mut self) {
        let man = self.man_state();
        let (fill, margin, tag, en) = (man.fill, man.margin, man.tag, man.en);
        let least = 1 + i64::from(std::mem::take(&mut man.hanging));
        man.in_heading = false;
        // Nothing is beside a tag of more than one line, or one that a margin
        // character follows.
        let first = self.env.temporary;
        let from = first.unwrap_or(margin);
        self.env.partial.pending = 0;
        strip_spaces(&mut self.env);
        // The tag's own spaces do not stretch with the line.
        for node in &mut self.env.partial.nodes {
            if let Node::Space { width, .. } = *node {
                *node = Node::Motion(width);
            }
        }
        let hor = self.dev.hor;
        let column = |at: i64| quantum(at, hor);
        let room = column(margin + tag) - column(from) - self.env.partial.width;
        let marked = self.env.margin.is_some();
        if first.is_some() && !marked && room >= least * en {
            self.append(Node::Motion(room));
            self.web_tag("col 2");
            self.env.partial.start = self.env.partial.width;
        } else {
            self.break_line(false);
        }
        self.roman();
        self.env.indent = margin + tag;
        // `.nf` before the tag goes on after it.
        self.env.fill &= fill;
        self.realign();
    }

    fn heading_line(&mut self, args: &[Text]) {
        self.end_synopsis();
        // With -mandoc, the page before this one can be mdoc's.
        let changed = self.settings.man && self.mdoc.is_some();
        if changed {
            self.end_paragraph();
            self.mdoc = None;
            let own = |name: &Name| matches!(name, Name::Mdoc(m) if *m != super::mdoc::FIRST);
            self.names.retain(|_, name| !own(name));
            self.man_strings();
        }
        if std::mem::take(&mut self.choosing) || changed {
            self.manual_fonts();
            self.env.hyphenation = self.title_hyphenation();
            for name in MACROS {
                self.names.insert((*name).into(), Name::Man(name));
            }
        }
        let part = |i: usize| match args.get(i) {
            Some(arg) => join(&[&text("\\&"), arg]),
            None => vec![],
        };
        let name = args.first().map_or(&[][..], |a| a);
        let section = args.get(1).map_or(&[][..], |a| a);
        let name = self.topic(name);
        self.title_page([
            name,
            join(&[&text("("), section, &text(")")]),
            part(2),
            part(3),
            if args.len() < 5 {
                text(self.locale.manual(&plain(section)))
            } else {
                part(4)
            },
        ]);
    }

    /// Whether the document is to have an outline.
    pub(crate) fn has_outline(&self) -> bool {
        self.settings.device == Device::Pdf && self.settings.intermediate
    }

    /// Put a heading into the outline.
    pub(crate) fn bookmark(&mut self, title: &[Item], level: i64) {
        if self.has_outline() {
            let read = self.characters_read;
            let title = words_of(&self.nodes_of(title));
            self.characters_read = read;
            self.place_bookmark(&title, level);
        }
    }

    /// Mark this place in a PDF, and put it into the outline.
    fn place_bookmark(&mut self, title: &str, level: i64) {
        let mut shown = String::new();
        for c in title.chars() {
            match c {
                '(' | ')' | '\\' => shown.extend(['\\', c]),
                ' '..='~' => shown.push(c),
                c => shown += &format!("\\[u{:04X}]", c as u32),
            }
        }
        let man = self.man_state();
        man.bookmarks += 1;
        let name = format!("/pdf:bm{}", man.bookmarks);
        let place = 5000 - self.position_now().max(0);
        self.raw_output(&format!(
            "x X ps:exec [/Dest {name} /View [/FitH {place} u] /DEST pdfmark"
        ));
        self.raw_output(&format!(
            "x X ps:exec [/Dest {name} /Title ({shown}) /Level {level} /OUT pdfmark"
        ));
    }

    /// How far text and subheadings stand from the headings.
    pub(crate) fn man_indent(&mut self) -> (i64, i64) {
        let man = self.man_state();
        (man.indent, man.heading)
    }

    pub(crate) fn start_heading(&mut self) {
        let font = self.named_font("HF", "B");
        self.select_font(&font);
        self.env.previous_font = self.env.font;
        self.man_state().in_heading = true;
    }

    /// Start a manual page with its name, section, date, source, and manual.
    pub(crate) fn title_page(&mut self, parts: [Vec<Item>; 5]) {
        // Text before the first header becomes part of what follows it.
        let again = self.man_state().title.is_some();
        if again {
            self.end_paragraph();
        } else {
            self.man_layout();
        }
        self.realign();
        let [name, section, date, source, manual] = parts.map(|part| self.nodes_of(&part));
        let title = Title {
            name,
            section,
            date,
            source,
            manual,
            mdoc: self.mdoc.is_some(),
            marked: false,
        };
        let man = self.man_state();
        man.margin = man.indent;
        man.tag = man.indent;
        man.outer.clear();
        self.env.indent = 0;
        self.env.fill = true;
        if self.man_state().continuous {
            if self.man_state().title.is_some() {
                self.end_page();
                if !self.is_web() {
                    let rule = if self.settings.device == Device::Utf8 {
                        "\\[u2500]"
                    } else {
                        "-"
                    };
                    let columns = self.man_state().title_length / HORIZONTAL + 1;
                    let columns = columns.min(super::tty::COLUMNS);
                    let rule = self.nodes_of(&text(&rule.repeat(columns as usize)));
                    self.output(rule);
                }
            }
            // No page is this long; the end sets the length it came to.
            self.top.length = i64::from(i32::MAX) * VERTICAL;
            self.man_state().title = Some(title);
            self.print_header();
            let vee = self.man_state().vee;
            self.space(vee);
            self.top.no_space = true;
        } else if self.man_state().title.is_some() {
            self.man_state().next_title = Some(title);
            self.eject();
        } else {
            self.man_state().title = Some(title);
            self.top.traps.push((0, "an-top".into()));
            let foot = match self.dev.tty {
                true => 6 * VERTICAL,
                false => self.man_state().footer + self.dev.inch / 2,
            };
            self.top.traps.push((-foot, "an-foot".into()));
            if !self.top.started && !self.dev.tty && self.settings.first_page.is_none() {
                self.page_number = self.number_of("P");
            }
            if self.top.started && self.top.position == 0 {
                self.spring("an-top");
            }
            self.start_page();
        }
        if again {
            // What the page before set, such as `.nh`, ends with it.
            self.man_layout();
        }
    }

    /// Print a title line with settings of its own.
    fn man_title(&mut self, left: Vec<Node>, center: Vec<Node>, right: Vec<Node>) {
        let old = self.title_look();
        self.title(left, center, right);
        self.env = old;
        self.settle();
    }

    /// Have settings of its own for a title line.
    fn title_look(&mut self) -> Env {
        let mut env = Env::new(self.settings.device);
        env.title_length = self.man_state().title_length;
        env.spacing = self.man_state().vee;
        let old = std::mem::replace(&mut self.env, env);
        let size = self.man_state().size;
        if size > 0 {
            self.set_size(size);
        }
        old
    }

    pub(crate) fn rename(&mut self, name: Vec<Node>, section: Vec<Node>) {
        if let Some(title) = &mut self.man_state().title {
            title.name = name;
            title.section = section;
        }
    }

    /// The page's name and section, with the middle of a long name left out.
    fn label(&mut self, header: bool) -> Vec<Node> {
        let (length, en) = (self.man_state().title_length, self.man_state().en);
        let title = self.man_state().title.clone().unwrap_or_default();
        let room = length - width(&title.manual) - 1;
        let own = width(&title.section);
        let mut name = title.name;
        if title.mdoc {
            // Only its beginning, above the page, and all of it below.
            if header {
                let room = (length + en - width(&title.manual)) / 2 - 3 * en;
                while name.len() > 1 && width(&name) > room {
                    name.pop();
                }
            }
            name.extend(title.section);
            return name;
        }
        if name.len() > 1 && 2 * (width(&name) + own) > room {
            let dots = self.nodes_of(&text("\\f[I]..."));
            let room = room - 2 * (own + width(&dots));
            // As many go from each side of the middle, what has no width counts
            // too, and the first two stay with the last one.
            let odd = name.len() % 2;
            let kept = |&(first, last): &(usize, usize)| {
                2 * (width(&name[..first]) + width(&name[name.len() - last..])) <= room
            };
            let (first, last) = (2..name.len() / 2)
                .rev()
                .map(|half| (half, half + odd))
                .chain([(2, 2)])
                .find(kept)
                .unwrap_or((2, 1));
            let end = name[name.len() - last..].to_vec();
            name.truncate(first);
            name.extend(dots);
            name.extend(end);
        }
        name.extend(title.section);
        name
    }

    fn print_header(&mut self) {
        let outlined = self.has_outline();
        let title = self.man_state().title.as_mut();
        if let Some(title) = title.filter(|title| outlined && !title.marked) {
            title.marked = true;
            let mark = words_of(&title.name) + &words_of(&title.section);
            self.place_bookmark(&mark, 1);
        }
        if self.is_web() {
            // The browser's window has the title, and shows a heading.
            let title = self.man_state().title.clone().unwrap_or_default();
            let name = words_of(&title.name) + &words_of(&title.section);
            let old = self.title_look();
            self.web_tag("tl");
            for c in name.chars() {
                self.add_char(c);
            }
            let nodes = std::mem::take(&mut self.env.partial.nodes);
            self.output(nodes);
            self.env = old;
            return;
        }
        let label = self.label(true);
        let manual = self.man_state().title.clone().unwrap_or_default().manual;
        self.man_title(label.clone(), manual, label);
    }

    fn print_footer(&mut self, numbered: bool) {
        let label = self.label(false);
        let title = self.man_state().title.clone().unwrap_or_default();
        // A column stays free before the date.
        let (hor, en) = (self.dev.hor, self.man_state().en);
        let room = (self.man_state().title_length - width(&title.date) - en) / 2;
        let room = room / hor * hor;
        let mut source = title.source;
        if width(&source) > room {
            let dots = self.nodes_of(&text("..."));
            while width(&source) + width(&dots) > room && !source.is_empty() {
                source.pop();
            }
            source.extend(dots);
        }
        let right = if numbered {
            // Pages past the one that `X` names have letters after its number.
            let (page, last) = (self.page_number, self.number_of("X"));
            let more = page - last;
            let page = match u8::try_from(more) {
                Ok(more @ 1..=26) if last > 0 => format!("{last}{}", char::from(b'`' + more)),
                _ => page.to_string(),
            };
            let old = self.title_look();
            let number = self.nodes_of(&text(&page));
            self.env = old;
            self.settle();
            number
        } else {
            label
        };
        self.man_title(source, title.date, right);
    }

    /// The footer that ends a page of a continuous document.
    fn end_page(&mut self) {
        self.break_line(false);
        if self.man_state().title.is_some() && !self.is_web() {
            if !self.top.no_space {
                let vee = self.man_state().vee;
                self.space(vee);
            }
            self.print_footer(false);
        }
    }

    /// Finish the document after its last line.
    pub(crate) fn end_man(&mut self) {
        while !self.diversions.is_empty() {
            self.end_diversion();
        }
        if self.man_state().continuous && self.man_state().title.is_some() {
            self.end_page();
            self.top.length = self.top.position.max(self.dev.vert);
        }
    }
}

/// A link's address: the text without the escapes that say where it may break.
pub(crate) fn target(items: &[Item]) -> String {
    plain(items)
        .replace("\\-", "-")
        .replace("\\:", "")
        .replace("\\%", "")
        .replace("\\&", "")
        .replace("\\/", "")
        .replace("\\,", "")
        .replace("\\[ti]", "~")
        .replace("\\(ti", "~")
        .replace("\\[ha]", "^")
        .replace("\\[aq]", "'")
        .replace("\\[dq]", "\"")
}

/// An argument as source text, for an expression.
fn source(arg: &Text) -> String {
    plain(arg)
}
