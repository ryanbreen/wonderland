use super::*;
use bu_bytes::{ByteSlice, Charset};
use std::ops::Range;

/// The columns of a terminal that a text takes. In the C locale, a byte that is
/// not in ASCII is no character that has any.
pub(super) fn width(s: &[u8]) -> usize {
    if s.iter().all(|b| matches!(b, b' '..=b'~')) {
        return s.len();
    }
    if Charset::of_locale() == Charset::Bytes {
        return s.iter().filter(|b| matches!(b, b' '..=b'~')).count();
    }
    s.units()
        .map(|u| {
            u.scalar()
                .map_or(1, |c| bu_locale::wcwidth(c).max(0) as usize)
        })
        .sum()
}

/// A name as the style writes it.
pub(super) fn quoted_name(style: bu_quote::Style, name: &OsStr) -> Cow<'_, [u8]> {
    use bu_quote::Style::*;
    let name = name.as_bytes();
    // No style of these changes a name that has nothing else in it.
    let is_plain = |b: &u8| b.is_ascii_alphanumeric() || b"+,-./:@_%".contains(b);
    let is_kept = match style {
        Literal => true,
        Shell | ShellEscape | CMaybe | Escape => !name.is_empty() && name.iter().all(is_plain),
        _ => false,
    };
    if is_kept {
        return name.into();
    }
    style.quote_bytes(name).into()
}

/// A quoted name with ? for each character that moves the cursor, if -q asks
/// for that.
pub(super) fn masked<'n>(o: &Options, quoted: Cow<'n, [u8]>) -> Cow<'n, [u8]> {
    if !o.mask || quoted.iter().all(|b| matches!(b, b' '..=b'~')) {
        return quoted;
    }
    let units = Charset::of_locale().units(&quoted);
    let text = units.map(|u| u.scalar().unwrap_or('?')).map(|ch| {
        if bu_locale::wcwidth(ch) < 0 {
            '?'
        } else {
            ch
        }
    });
    text.collect::<String>().into_bytes().into()
}

/// The same, where the marks that follow the names are escaped in them, so that
/// none is taken for a mark.
pub(super) fn marked_name<'n>(o: &Options, name: &'n OsStr) -> Cow<'n, [u8]> {
    use bu_quote::Style::{self, *};
    let marks: &[u8] = match o.mark {
        Indicator::None | Indicator::Slash => b"",
        Indicator::Type => b"*=>@|",
        Indicator::Classify => b"=>@|",
    };
    let is_mark = |b: &u8| marks.contains(b);
    let quoted = quoted_name(o.quote, name);
    if o.quote == Literal || !name.as_bytes().iter().any(is_mark) {
        return quoted;
    }
    let always = |style: Style| style.quote_bytes(name.as_bytes()).into();
    match o.quote {
        Shell if *quoted == *name.as_bytes() => always(ShellAlways),
        ShellEscape if *quoted == *name.as_bytes() => always(ShellEscapeAlways),
        CMaybe => always(C),
        Escape | C | Locale | CLocale => {
            let mut out = Vec::with_capacity(quoted.len() + 4);
            for b in quoted.iter() {
                if is_mark(b) {
                    out.push(b'\\');
                }
                out.push(*b);
            }
            out.into()
        }
        _ => quoted,
    }
}

#[test]
fn marks_in_a_name_are_no_marks_of_the_listing() {
    use bu_quote::Style::*;
    let parse = |option| {
        let option = bu_opt::OptionValue {
            name: option,
            value: None,
        };
        Options::parse("ls", &[option]).unwrap_or_else(|_| panic!())
    };
    // ls -m --quoting-style=STYLE of Debian 13, with -F and with --file-type.
    for (style, name, all, kinds) in [
        (Escape, "a*", "a*", r"a\*"),
        (Escape, "a@", r"a\@", r"a\@"),
        (C, "a=", r#""a\=""#, r#""a\=""#),
        (Shell, "a@", "'a@'", "'a@'"),
        (ShellEscape, "a@", "'a@'", "'a@'"),
        (CMaybe, "a*", "a*", r#""a*""#),
        (CMaybe, "a|", r#""a|""#, r#""a|""#),
        (Literal, "a@", "a@", "a@"),
    ] {
        for (option, expected) in [("-F", all), ("file-type", kinds), ("-p", "")] {
            let mut o = parse(option);
            o.quote = style;
            let plain = quoted_name(style, OsStr::new(name));
            let expected = match option {
                "-p" => &plain,
                _ => expected.as_bytes(),
            };
            assert_eq!(
                *marked_name(&o, OsStr::new(name)),
                *expected,
                "{option} {name}"
            );
        }
    }
}

#[test]
fn non_utf8_names_keep_their_bytes() {
    use bu_quote::Style::*;
    let name = OsStr::from_bytes(b"child\xff");
    assert_eq!(*quoted_name(Literal, name), *b"child\xff");
    assert_eq!(*quoted_name(Escape, name), *br"child\377");
    assert_eq!(*quoted_name(C, name), *br#""child\377""#);
    assert_eq!(*quoted_name(ShellEscape, name), *br"'child'$'\377'");
}

/// The mark of a file's kind.
fn mark(mode: u32) -> &'static str {
    match mode & KIND {
        DIRECTORY => "/",
        SYMLINK => "@",
        0o140000 => "=",
        0o010000 => "|",
        CHARACTERS | BLOCKS => "",
        _ if mode & 0o111 != 0 => "*",
        _ => "",
    }
}

/// The end and the width of a file in the columns, whose texts are together,
/// and its name, whose color has these bounds.
struct Cell {
    end: usize,
    width: usize,
    name: usize,
    color: Option<Range<usize>>,
}

/// Whether a name with a color goes on in the next line of a terminal. The
/// length counts bytes, as the original does. What is right of the name has to
/// lose the color then.
fn goes_on(start: usize, name: usize, width: usize) -> bool {
    width != 0 && name != 0 && start / width != (start + name - 1) / width
}

/// What clears the rest of a line.
const CLEAR: &[u8] = b"\x1b[K";

/// Write a cell that starts in this column, with `reset` before its color if it
/// is the first one that has any.
fn write_cell(
    out: &mut impl Write,
    (text, from): (&[u8], usize),
    cell: &Cell,
    column: usize,
    width: usize,
    reset: &mut Option<Vec<u8>>,
) -> io::Result<()> {
    let Some(color) = &cell.color else {
        return out.write_all(&text[from..cell.end]);
    };
    out.write_all(&text[from..color.start])?;
    out.write_all(&reset.take().unwrap_or_default())?;
    out.write_all(&text[color.start..color.end])?;
    if goes_on(column, cell.name, width) {
        out.write_all(CLEAR)?;
    }
    out.write_all(&text[color.end..cell.end])
}

/// What `Listing::name` wrote: how wide it is, where the line has a use for
/// that, where the name is, and what its color holds.
struct Shown {
    width: usize,
    span: Range<usize>,
    color: Option<Range<usize>>,
}

/// What stands before the names: the text of each field of each file.
#[derive(Default)]
pub(super) struct Fields {
    /// Whether each column starts at its left, and how wide it is.
    columns: Vec<(bool, usize)>,
    /// The columns of the owner, the group, and the author.
    accounts: Range<usize>,
    /// The names have no columns, so the numbers before them have none.
    tight: bool,
    text: Vec<u8>,
    /// Where each field ends, how wide it is, and whether it starts at the
    /// left of its column.
    ends: Vec<(usize, usize, bool)>,
}

impl Entry<'_> {
    fn is_device(&self) -> bool {
        matches!(self.mode & KIND, CHARACTERS | BLOCKS)
    }
}

impl Fields {
    /// None yet, in the memory of the fields of another directory.
    fn new(o: &Options, rows: usize, room: Self) -> Self {
        let Self {
            mut text, mut ends, ..
        } = room;
        text.clear();
        ends.clear();
        let long = o.format == Format::Long;
        let columns: Vec<_> = [
            (o.inode, false),
            (o.show_blocks, false),
            (long, true),
            (long, false),
            (long && o.owner, true),
            (long && o.group, true),
            (long && o.author, true),
            (o.context, true),
            (long, false),
            (long, true),
        ]
        .into_iter()
        .filter(|column| column.0)
        .map(|column| (column.1, 0))
        .collect();
        ends.reserve(rows * columns.len());
        Self {
            ends,
            accounts: if long {
                let start = usize::from(o.inode) + usize::from(o.show_blocks) + 2;
                let shown = [o.owner, o.group, o.author, o.context];
                start..start + shown.map(usize::from).into_iter().sum::<usize>()
            } else {
                0..0
            },
            columns,
            tight: o.format == Format::Comma,
            text,
        }
    }
    /// End a field that was written to `text`.
    fn end(&mut self, is_number: bool) {
        let start = self.ends.last().map_or(0, |end| end.0);
        let width = width(&self.text[start..]);
        let column = self.ends.len() % self.columns.len();
        let (left, room) = &mut self.columns[column];
        *room = width.max(*room);
        self.ends
            .push((self.text.len(), width, *left && !is_number));
    }
    fn push(&mut self, text: &[u8]) {
        self.text.extend_from_slice(text);
        self.end(false);
    }
    fn format(&mut self, text: impl std::fmt::Display) {
        // Memory takes every write.
        let _ = write!(self.text, "{text}");
        self.end(false);
    }
    /// A number ends at the right, also in a column of names.
    fn number(&mut self, number: u64) {
        let _ = write!(self.text, "{number}");
        self.end(true);
    }
    /// Write the fields of a file, each with the space of its column. Gives
    /// their width, and how long the ones are that follow the accounts.
    fn write(&self, row: usize, line: &mut Vec<u8>) -> (usize, usize) {
        let count = self.columns.len();
        let mut start = match (row * count).checked_sub(1) {
            Some(before) if count != 0 => self.ends[before].0,
            _ => 0,
        };
        let mut wide = 0;
        let mut rest = line.len();
        for (i, &(_, room)) in self.columns.iter().enumerate() {
            let (end, width, left) = self.ends[row * count + i];
            // The last one, which the time is, is as wide as it is.
            let is_last = left && i + 1 == count;
            let pad = if is_last || self.tight {
                0
            } else {
                room - width
            };
            let spaces = std::iter::repeat_n(b' ', pad);
            if !left {
                line.extend(spaces.clone());
            }
            line.extend_from_slice(&self.text[start..end]);
            if left {
                line.extend(spaces);
            }
            line.push(b' ');
            wide += width + pad + 1;
            start = end;
            if self.accounts.contains(&i) {
                rest = line.len();
            }
        }
        (wide, line.len() - rest)
    }
}

/// A device's major and minor numbers.
fn device(dev: u64) -> (u64, u64) {
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    return (bu_sys::device::major(dev), bu_sys::device::minor(dev));
    #[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
    ((dev >> 8) & 0xfff, (dev & 255) | ((dev >> 12) & 0xffffff00))
}

impl Listing<'_> {
    /// What starts a terminal's link to a file, with every symbolic link in
    /// the path followed. None without --hyperlink.
    pub(super) fn link_start(&self, path: &Path) -> Option<Vec<u8>> {
        if !self.o.hyperlink {
            return None;
        }
        let mut path = std::path::absolute(path).ok()?;
        // The last name may be missing, or be a link to a missing one.
        for _ in 0..40 {
            if let Ok(found) = fs::canonicalize(&path) {
                path = found;
                break;
            }
            let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
                break;
            };
            let parent = fs::canonicalize(parent).unwrap_or_else(|_| parent.into());
            path = match fs::read_link(&path) {
                Ok(target) => parent.join(target),
                Err(_) => {
                    path = parent.join(name);
                    break;
                }
            };
        }
        let mut start = b"\x1b]8;;file://".to_vec();
        start.extend_from_slice(self.host.as_encoded_bytes());
        for &b in path.as_os_str().as_bytes() {
            if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
                start.push(b)
            } else {
                let _ = write!(start, "%{b:02x}");
            }
        }
        start.push(b'\x07');
        Some(start)
    }
    /// The key of a file's color. One that has no color is passed over for the
    /// next one that says less of the file.
    fn color(&self, mode: u32, links: u64, capable: bool) -> &'static str {
        let or = |keys: &[(bool, &'static str)], last| {
            let mut keys = keys.iter().filter(|key| key.0).map(|key| key.1);
            keys.find(|key| self.all_colors.is_set(key)).unwrap_or(last)
        };
        match mode & KIND {
            DIRECTORY => {
                let (sticky, open) = (mode & 0o1000 != 0, mode & 2 != 0);
                or(
                    &[(sticky && open, "tw"), (open, "ow"), (sticky, "st")],
                    "di",
                )
            }
            SYMLINK => "ln",
            0o140000 => "so",
            0o010000 => "pi",
            CHARACTERS => "cd",
            BLOCKS => "bd",
            _ => {
                let keys = [
                    (mode & 0o4000 != 0, "su"),
                    (mode & 0o2000 != 0, "sg"),
                    (capable, "ca"),
                    (mode & 0o111 != 0, "ex"),
                    (links > 1, "mh"),
                ];
                or(&keys, "fi")
            }
        }
    }
    /// Write a name after what the line has already, with its color and mark,
    /// and `link` around it, which starts a link of the terminal. `column` is
    /// where it starts, if that is known.
    fn name(
        &mut self,
        line: &mut Vec<u8>,
        (name, quoted): (&OsStr, &[u8]),
        mode: Option<u32>,
        entry: Option<&Entry>,
        (link, is_aligned): (Option<&[u8]>, bool),
        column: Option<usize>,
    ) -> Shown {
        let mark = mode.map_or("", mark);
        let start = line.len();
        // Where the names are aligned, the quotes around one are no part of it.
        let outer = usize::from(link.is_some() && is_aligned && *quoted != *name.as_bytes());
        let quoted = masked(self.o, quoted.into());
        let is_colored = self.o.color && {
            let target = || entry?.link.as_deref()?.meta.as_ref();
            let look = entry.and_then(|e| e.look.as_ref());
            let color = match mode {
                None if self.missing_color => "mi",
                None => "or",
                Some(mode) if mode & KIND != SYMLINK || !(self.check_links || self.link_target) => {
                    let capable = entry.is_some_and(|entry| entry.capable);
                    self.color(mode, look.map_or(1, |look| look.links), capable)
                }
                Some(_) => match target() {
                    None if self.orphan_color || self.link_target => "or",
                    Some(m) if self.link_target => self.color(m.mode(), m.nlink(), false),
                    _ => "ln",
                },
            };
            self.colors.start(line, color, name.as_bytes())
        };
        let (before, rest) = quoted.split_at(outer);
        let (inner, after) = rest.split_at(rest.len() - outer);
        line.extend_from_slice(before);
        line.extend_from_slice(link.unwrap_or_default());
        line.extend_from_slice(inner);
        if link.is_some() {
            line.extend_from_slice(b"\x1b]8;;\x07");
        }
        line.extend_from_slice(after);
        let span = line.len() - quoted.len()..line.len();
        if is_colored {
            self.colors.end(line);
        }
        let color = is_colored.then_some(start..line.len());
        if is_colored && column.is_some_and(|at| goes_on(at, quoted.len(), self.o.width)) {
            line.extend_from_slice(CLEAR);
        }
        let has_width = !matches!(self.o.format, Format::One | Format::Long);
        let mut wide = if has_width { width(&quoted) } else { 0 };
        let show = match self.o.mark {
            Indicator::None => false,
            Indicator::Slash => mark == "/",
            Indicator::Type => mark != "*",
            Indicator::Classify => true,
        };
        if show && !(mark == "@" && entry.is_some() && self.o.format == Format::Long) {
            line.extend_from_slice(mark.as_bytes());
            wide += mark.len();
        }
        Shown {
            width: wide,
            span,
            color,
        }
    }
    /// The fields of a file that cannot be looked at.
    fn unknown(&self, mode: u32, has_lists: bool, fields: &mut Fields) {
        let o = self.o;
        let before = usize::from(o.inode) + usize::from(o.show_blocks);
        let count = fields.columns.len();
        let long = o.format == Format::Long;
        for i in 0..count {
            if long && i == before {
                // One more where another file shows that it has a list.
                let list = if has_lists { "?" } else { "" };
                let kind = &bu_sys::mode_string(mode)[..1];
                fields.format(format_args!("{kind}?????????{list}"));
            } else if long && i + 1 == count {
                // The space that the time of the epoch takes, with ? at its end.
                let epoch = Timestamp::new(0, 0).ok();
                let text = epoch.and_then(|t| self.time_text(t)).unwrap_or_default();
                let room = width(&text);
                fields.format(format_args!("{:>room$}", "?"));
            } else {
                fields.push(b"?");
            }
        }
    }
    fn fields(&self, e: &Entry, minors: usize, has_lists: bool, fields: &mut Fields) {
        let o = self.o;
        let Some(look) = &e.look else {
            return self.unknown(e.mode, has_lists, fields);
        };
        if o.inode {
            fields.number(look.inode);
        }
        if o.show_blocks {
            fields.push(&o.blocks.format(look.space, &self.numbers));
        }
        if o.format == Format::Long {
            let mark = if e.acl { "+" } else { "" };
            fields.format(format_args!("{}{mark}", bu_sys::mode_string(e.mode)));
            fields.number(look.links);
            let mut account = |shown: bool, id: u32, name: fn(u32) -> Option<OsString>| {
                if !shown {
                    return;
                }
                match (!o.numeric).then(|| name(id)).flatten() {
                    Some(name) => fields.push(name.as_bytes()),
                    None => fields.number(id.into()),
                }
            };
            account(o.owner, look.owner, bu_sys::listed_owner);
            account(o.group, look.group, bu_sys::listed_group);
            account(o.author, look.owner, bu_sys::listed_owner);
        }
        if o.context {
            fields.push(b"?");
        }
        if o.format == Format::Long {
            if e.is_device() {
                let (major, minor) = device(look.device);
                fields.format(format_args!("{major}, {minor:>minors$}"));
            } else {
                fields.push(&o.size.format(look.size.into(), &self.numbers));
            }
            let time = look.time.and_then(|t| self.time_text(t));
            fields.push(&time.unwrap_or_else(|| b"-".into()));
        }
    }
    fn time_text(&self, t: Timestamp) -> Option<Vec<u8>> {
        let format = self.style.choose(t, self.now);
        let write = |format, times| self.zone.format_in(t, format, times).ok();
        Some(match (&self.aligned, month(format)) {
            (Some(aligned), Some(at)) => {
                let mut text = write(&format[..at], &self.times)?;
                text.extend(write(b"%b", aligned)?);
                text.extend(write(&format[at + 2..], &self.times)?);
                text
            }
            _ => write(format, &self.times)?,
        })
    }
    /// List the names of a directory, or operands. The columns have room for
    /// the `others` too, the operands that are directories.
    pub(super) fn render(
        &mut self,
        entries: &[Entry],
        others: &[Entry],
        dir: Option<&Path>,
        out: &mut impl Write,
    ) -> io::Result<()> {
        let o = self.o;
        let long = o.format == Format::Long;
        if dir.is_some() && (long || o.show_blocks) {
            let bytes = entries
                .iter()
                .filter_map(|e| e.look.as_ref())
                .map(|look| look.space)
                .sum();
            let label = text!("%s%s ", if o.dired { "  " } else { "" }, tr!("total"));
            let total = o.blocks.format(bytes, &self.numbers);
            self.position += label.len() + total.len() + 1;
            out.write_all(&label)?;
            out.write_all(&total)?;
            out.write_all(self.end())?;
        }
        if entries.is_empty() {
            return Ok(());
        }
        // The minor numbers of all devices end in one column, and so do the major ones.
        let all = || entries.iter().chain(others);
        let devices = all().filter(|e| long && e.is_device());
        let minors = devices
            .filter_map(|e| e.look.as_ref())
            .map(|look| device(look.device).1.to_string().len())
            .max()
            .unwrap_or(0);
        let has_lists = all().any(|e| e.acl);
        let mut fields = Fields::new(o, entries.len(), std::mem::take(&mut self.fields));
        if !fields.columns.is_empty() {
            for entry in all() {
                self.fields(entry, minors, has_lists, &mut fields);
            }
        }
        let names = entries.iter().map(|e| marked_name(o, e.name));
        let names: Vec<Cow<'_, [u8]>> = names.collect();
        let is_quoted = |i: usize| *names[i] != *entries[i].name.as_bytes();
        let align = o.aligns()
            && ((0..names.len()).any(is_quoted)
                || others
                    .iter()
                    .any(|e| *marked_name(o, e.name) != *e.name.as_bytes()));
        // In columns, the first name to be shown may be another than here.
        let in_columns = matches!(o.format, Format::Columns | Format::Across);
        let is_started = !in_columns || self.colors.replace_started(true);
        // One file after the other, or all of them where the widths matter first.
        let mut text = Vec::new();
        let mut cells = Vec::new();
        let mut pos = 0;
        for (i, entry) in entries.iter().enumerate() {
            if !in_columns {
                text.clear();
            }
            let mut wide = 0;
            let before = text.len();
            self.colors.normal(&mut text);
            let has_normal = text.len() != before;
            if o.dired {
                text.extend_from_slice(b"  ");
                wide += 2;
            }
            let (field_width, rest) = fields.write(i, &mut text);
            wide += field_width;
            if align && !is_quoted(i) {
                text.push(b' ');
                wide += 1;
            }
            let link = o
                .hyperlink
                .then(|| self.link_start(&path_of(dir, entry.name)))
                .flatten();
            let name = (entry.name, &names[i][..]);
            let mode = Some(entry.mode);
            let column = match o.format {
                Format::One => Some(0),
                // The original counts from the accounts.
                Format::Long => Some(rest),
                _ => None,
            };
            let link = (link.as_deref(), align);
            let shown = self.name(&mut text, name, mode, Some(entry), link, column);
            wide += shown.width;
            if let Some(Link {
                target: Some(target),
                meta,
            }) = entry.link.as_deref()
            {
                text.extend_from_slice(b" -> ");
                let name = target.as_os_str();
                let name = (name, &marked_name(o, name)[..]);
                // A link of the terminal leads from here to the same place.
                let mode = meta.as_ref().map(MetadataExt::mode);
                let column = Some(rest + names[i].len() + 4);
                self.name(&mut text, name, mode, None, link, column);
            }
            let cell = Cell {
                end: text.len(),
                width: wide,
                name: shown.span.len(),
                color: match shown.color {
                    Some(color) if has_normal => Some(before..color.end),
                    color => color,
                },
            };
            match o.format {
                Format::Columns | Format::Across => cells.push(cell),
                Format::Comma => {
                    if i != 0 {
                        if o.width != 0 && pos + 2 + wide >= o.width {
                            out.write_all(b",")?;
                            out.write_all(self.end())?;
                            pos = 0
                        } else {
                            out.write_all(b", ")?;
                            pos += 2
                        }
                    }
                    write_cell(out, (&text, 0), &cell, pos, o.width, &mut None)?;
                    pos += wide;
                }
                Format::One | Format::Long => {
                    text.extend_from_slice(self.end());
                    if o.dired {
                        self.names.extend([
                            self.position + shown.span.start,
                            self.position + shown.span.end,
                        ]);
                        self.position += text.len();
                    }
                    out.write_all(&text)?;
                }
            }
        }
        self.fields = fields;
        match o.format {
            Format::Columns | Format::Across => {
                let mut reset = Vec::new();
                if !is_started {
                    let is_colored = cells.iter().any(|cell| cell.color.is_some());
                    self.colors.replace_started(is_colored);
                    self.colors.end(&mut reset);
                }
                columns(out, &text, &cells, Some(reset), o)
            }
            Format::Comma => out.write_all(self.end()),
            Format::One | Format::Long => Ok(()),
        }
    }
}

const SPACES: [u8; 32] = [b' '; 32];

// Evaluate candidate column counts against display widths, not encoded
// byte counts. The final column needs neither a gap nor trailing padding.
// `reset` goes before the first color.
fn columns(
    out: &mut impl Write,
    text: &[u8],
    cells: &[Cell],
    mut reset: Option<Vec<u8>>,
    o: &Options,
) -> io::Result<()> {
    let n = cells.len();
    // The one line without an end has no tab stops.
    let tab = if o.width == 0 { 0 } else { o.tab };
    // In other lines, a name without a width has a column all the same.
    let least = usize::from(o.width != 0);
    let limit = if o.width == 0 {
        n
    } else {
        n.min(o.width.div_ceil(3))
    };
    for cols in (1..=limit).rev() {
        let rows = n.div_ceil(cols);
        let across = o.format == Format::Across;
        let too_wide = |total| cols > 1 && o.width != 0 && total > 3 * cols && total >= o.width;
        let mut widths = vec![0; cols];
        if across {
            for (i, c) in cells.iter().enumerate() {
                widths[i % cols] = widths[i % cols].max(c.width).max(least)
            }
        } else {
            // The first columns often show that there are too many.
            let mut total = 2 * (cols - 1);
            for (width, column) in widths.iter_mut().zip(cells.chunks(rows)) {
                *width = column.iter().fold(least, |most, c| most.max(c.width));
                total += *width;
                if too_wide(total) {
                    break;
                }
            }
            if too_wide(total) {
                continue;
            }
        }
        // The last column counts as three at least. Columns that are all as narrow as
        // that fit by the limit alone, so 27 of them also in 80.
        let last = 3_usize.saturating_sub(widths[cols - 1]);
        let total = widths.iter().sum::<usize>() + 2 * (cols - 1) + last;
        if too_wide(total) {
            continue;
        }
        for row in 0..rows {
            let mut pos = 0;
            let mut next = 0;
            for (j, w) in widths.iter().enumerate() {
                let i = if across {
                    row * cols + j
                } else {
                    j * rows + row
                };
                let Some(c) = cells.get(i) else { break };
                while pos < next {
                    // A tab needs a stop past the next column (case across).
                    if tab != 0 && next / tab > (pos + 1) / tab {
                        out.write_all(b"\t")?;
                        pos += tab - pos % tab
                    } else {
                        // No stop is left on the way.
                        let spaces = (next - pos).min(SPACES.len());
                        out.write_all(&SPACES[..spaces])?;
                        pos += spaces
                    }
                }
                let start = i.checked_sub(1).map_or(0, |before| cells[before].end);
                write_cell(out, (text, start), c, pos, o.width, &mut reset)?;
                pos += c.width;
                next += w + 2;
            }
            out.write_all(if o.zero { b"\0" } else { b"\n" })?;
        }
        break;
    }
    Ok(())
}

/// Where a format has the first abbreviated month without flags.
fn month(format: &[u8]) -> Option<usize> {
    let mut at = 0;
    loop {
        at += format[at..].iter().position(|&b| b == b'%')?;
        match format.get(at + 1)? {
            b'b' => return Some(at),
            _ => at += 2,
        }
    }
}

/// The words with spaces after each abbreviated month that is shorter than
/// the longest one, or before one that is a number, as in `1月`. Nothing if
/// all have one width, or if one has a letter that is no character where LC_CTYPE is C. The original
/// leaves all of them as they are then.
pub(super) fn aligned(times: &Times) -> Option<Times> {
    if Charset::of_locale() == Charset::Bytes && times.short_months.iter().any(|name| !name.is_ascii()) {
        return None;
    }
    let widths = times.short_months.each_ref().map(|name| width(name));
    let most = widths.into_iter().max()?;
    if widths == [most; 12] {
        return None;
    }
    let mut times = times.clone();
    for (name, width) in times.short_months.iter_mut().zip(widths) {
        let is_number = name.first().is_some_and(u8::is_ascii_digit);
        let at = if is_number { 0 } else { name.len() };
        let spaces = std::iter::repeat_n(b' ', most - width);
        name.to_mut().splice(at..at, spaces);
    }
    Some(times)
}

#[test]
fn months_that_are_numbers_end_in_one_column() {
    let mut times = bu_nls::times::C.clone();
    let names = std::array::from_fn(|i| format!("{}\u{6708}", i + 1).into_bytes().into());
    times.short_months = names;
    let names = aligned(&times).unwrap().short_months;
    assert_eq!(*names[0], *" 1\u{6708}".as_bytes());
    assert_eq!(*names[11], *"12\u{6708}".as_bytes());
    times.short_months[0] = b"Jan"[..].into();
    assert_eq!(*aligned(&times).unwrap().short_months[0], *b"Jan ");
}
