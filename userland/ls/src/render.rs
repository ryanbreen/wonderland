use super::*;
use bu_bytes::ByteSlice;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::FileTypeExt;

pub(super) fn width(s: &[u8]) -> usize {
    s.units()
        .map(|u| {
            u.scalar()
                .map_or(1, |c| bu_locale::wcwidth(c).max(0) as usize)
        })
        .sum()
}

pub(super) fn quoted_name(style: bu_quote::Style, name: &std::ffi::OsStr) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    style.quote_bytes(name.as_bytes())
}

#[test]
fn non_utf8_names_keep_their_bytes() {
    use bu_quote::Style::*;
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::OsStr::from_bytes(b"child\xff");
    assert_eq!(quoted_name(Literal, name), b"child\xff");
    assert_eq!(quoted_name(Escape, name), br"child\377");
    assert_eq!(quoted_name(C, name), br#""child\377""#);
    assert_eq!(quoted_name(ShellEscape, name), br"'child'$'\377'");
}

/// The key of a file's color, and its mark.
fn kind(mode: u32) -> (&'static str, &'static str) {
    match mode & KIND {
        DIRECTORY => (
            match mode & 0o1002 {
                0o1002 => "tw",
                0o1000 => "st",
                2 => "ow",
                _ => "di",
            },
            "/",
        ),
        SYMLINK => ("ln", "@"),
        0o140000 => ("so", "="),
        0o010000 => ("pi", "|"),
        0o020000 => ("cd", ""),
        0o060000 => ("bd", ""),
        _ if mode & 0o111 == 0 => ("fi", ""),
        _ if mode & 0o4000 != 0 => ("su", "*"),
        _ if mode & 0o2000 != 0 => ("sg", "*"),
        _ => ("ex", "*"),
    }
}

struct Cell {
    bytes: Vec<u8>,
    width: usize,
    span: (usize, usize),
}
impl Cell {
    fn append(&mut self, bytes: &[u8], len: usize) {
        self.bytes.extend_from_slice(bytes);
        self.width += len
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
        use std::os::unix::ffi::OsStrExt;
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
                let _ = write!(start, "%{b:02X}");
            }
        }
        start.push(b'\x07');
        Some(start)
    }
    fn name(
        &mut self,
        c: &mut Cell,
        name: &std::ffi::OsStr,
        mode: Option<u32>,
        entry: Option<&Entry>,
    ) {
        let path = entry.map(|e| e.path.as_path());
        let (key, mark) = mode.map_or(("mi", ""), kind);
        let mut quoted = quoted_name(self.o.quote, name);
        if self.o.mask {
            quoted = quoted
                .units()
                .map(|u| u.scalar().unwrap_or('?'))
                .map(|ch| if bu_locale::wcwidth(ch) < 0 { '?' } else { ch })
                .collect::<String>()
                .into_bytes()
        }
        let mut color = key;
        if key == "ln" && self.check_links {
            let target = entry
                .and_then(|e| e.link.as_deref())
                .and_then(|link| link.meta.as_ref());
            color = match target {
                None if self.orphan_color => "or",
                Some(m) if self.link_target => kind(m.mode()).0,
                _ => color,
            };
        }
        let link = path.and_then(|p| self.link_start(p));
        if let Some(start) = &link {
            c.append(start, 0);
        }
        let painted = self.colors.paint(color, &quoted);
        if self.o.dired && path.is_some() {
            let start = c.bytes.len()
                + painted
                    .windows(quoted.len().max(1))
                    .position(|w| w == quoted)
                    .unwrap_or(0);
            c.span = (start, start + quoted.len());
        }
        c.append(&painted, width(&quoted));
        if link.is_some() {
            c.append(b"\x1b]8;;\x07", 0)
        }
        let show = match self.o.mark {
            Indicator::None => false,
            Indicator::Slash => mark == "/",
            Indicator::Type => mark != "*",
            Indicator::Classify => true,
        };
        if show && !(mark == "@" && path.is_some() && self.o.format == Format::Long) {
            c.append(mark.as_bytes(), mark.len())
        }
    }
    /// The fields of a file that cannot be looked at.
    fn unknown(&self, mode: u32) -> Vec<(OsString, bool)> {
        let o = self.o;
        let long = o.format == Format::Long;
        let mut fields = Vec::new();
        let mut unknown = |shown: bool, left: bool| {
            if shown {
                fields.push(("?".into(), left));
            }
        };
        unknown(o.inode, false);
        unknown(o.show_blocks, false);
        unknown(long, false);
        unknown(long, false);
        unknown(long && o.owner, true);
        unknown(long && o.group, true);
        unknown(long && o.author, true);
        unknown(o.context, true);
        unknown(long, false);
        if long {
            fields[usize::from(o.inode) + usize::from(o.show_blocks)] = (
                format!("{}?????????", &bu_sys::mode_string(mode)[..1]).into(),
                true,
            );
            // The space that the time of the epoch takes, with ? at its end.
            let epoch = Timestamp::new(0, 0).ok();
            let text = epoch.and_then(|t| self.time_text(t)).unwrap_or_default();
            let room = width(text.as_encoded_bytes());
            fields.push((format!("{:>room$}", "?").into(), true));
        }
        fields
    }
    fn fields(&self, e: &Entry, minors: usize) -> Vec<(OsString, bool)> {
        let o = self.o;
        let Some(m) = &e.meta else {
            return self.unknown(e.mode);
        };
        let mut fields = Vec::new();
        if o.inode {
            fields.push((m.ino().to_string().into(), false))
        }
        if o.show_blocks {
            let count = u128::from(m.blocks()) * 512;
            let count = o.blocks.format(count, &self.numbers);
            fields.push((OsString::from_vec(count), false))
        }
        if o.format == Format::Long {
            let mark = if e.acl { "+" } else { "" };
            fields.push((
                format!("{}{mark}", bu_sys::mode_string(m.mode())).into(),
                true,
            ));
            fields.push((m.nlink().to_string().into(), false));
            let owner = || {
                if o.numeric {
                    m.uid().to_string().into()
                } else {
                    bu_sys::owner_name(m.uid()).unwrap_or_else(|| m.uid().to_string().into())
                }
            };
            if o.owner {
                fields.push((owner(), true))
            }
            if o.group {
                let group = if o.numeric {
                    m.gid().to_string().into()
                } else {
                    bu_sys::group_name(m.gid()).unwrap_or_else(|| m.gid().to_string().into())
                };
                fields.push((group, true))
            }
            if o.author {
                fields.push((owner(), true))
            }
        }
        if o.context {
            fields.push(("?".into(), true))
        }
        if o.format == Format::Long {
            let size = if m.file_type().is_char_device() || m.file_type().is_block_device() {
                let (major, minor) = device(m.rdev());
                format!("{major}, {minor:>minors$}").into_bytes()
            } else {
                o.size.format(m.len().into(), &self.numbers)
            };
            fields.push((OsString::from_vec(size), false));
            let time = e.timestamp(o.time).and_then(|t| self.time_text(t));
            let time = time.unwrap_or_else(|| "-".into());
            fields.push((time, true))
        }
        fields
    }
    fn time_text(&self, t: Timestamp) -> Option<OsString> {
        let format = self.style.choose(t, self.now);
        let write = |format, times| self.zone.format_in(t, format, times).ok();
        let text = match (&self.aligned, month(format)) {
            (Some(aligned), Some(at)) => {
                let mut text = write(&format[..at], &self.times)?;
                text.extend(write(b"%b", aligned)?);
                text.extend(write(&format[at + 2..], &self.times)?);
                text
            }
            _ => write(format, &self.times)?,
        };
        Some(OsString::from_vec(text))
    }
    pub(super) fn render(
        &mut self,
        entries: &[Entry],
        dir: bool,
        out: &mut impl Write,
    ) -> io::Result<()> {
        let o = self.o;
        if dir && (o.format == Format::Long || o.show_blocks) {
            let bytes = entries
                .iter()
                .filter_map(|e| e.meta.as_ref())
                .map(|m| u128::from(m.blocks()) * 512)
                .sum();
            let label: &[u8] = if o.dired { b"  total " } else { b"total " };
            let total = o.blocks.format(bytes, &self.numbers);
            self.position += label.len() + total.len() + 1;
            out.write_all(label)?;
            out.write_all(&total)?;
            out.write_all(self.end())?;
        }
        // The minor numbers of all devices end in one column, and so do the major ones.
        let metas = entries.iter().filter_map(|e| e.meta.as_ref());
        let devices =
            metas.filter(|m| m.file_type().is_char_device() || m.file_type().is_block_device());
        let minors = devices
            .map(|m| device(m.rdev()).1.to_string().len())
            .max()
            .unwrap_or(0);
        let rows: Vec<_> = entries.iter().map(|e| self.fields(e, minors)).collect();
        let mut widths = vec![0; rows.first().map_or(0, Vec::len)];
        for fields in &rows {
            for ((value, _), w) in fields.iter().zip(&mut widths) {
                *w = (*w).max(width(value.as_encoded_bytes()))
            }
        }
        let align = matches!(o.format, Format::Columns | Format::Across | Format::Long)
            && matches!(
                o.quote,
                bu_quote::Style::Shell | bu_quote::Style::ShellEscape | bu_quote::Style::CMaybe
            )
            && entries
                .iter()
                .any(|e| quoted_name(o.quote, &e.name) != e.name.as_encoded_bytes());
        let mut cells = Vec::new();
        for (entry, fields) in entries.iter().zip(rows) {
            let mut c = Cell {
                bytes: vec![],
                width: 0,
                span: (0, 0),
            };
            if o.dired {
                c.append(b"  ", 2)
            }
            for (i, ((value, left), w)) in fields.iter().zip(&widths).enumerate() {
                // The time comes last and is as wide as it is.
                let time = o.format == Format::Long && i + 1 == fields.len();
                let room = w - width(value.as_encoded_bytes());
                let pad = " ".repeat(if time { 0 } else { room });
                if !left {
                    c.append(pad.as_bytes(), pad.len())
                }
                c.append(value.as_encoded_bytes(), width(value.as_encoded_bytes()));
                if *left {
                    c.append(pad.as_bytes(), pad.len())
                }
                c.append(b" ", 1)
            }
            if align && quoted_name(o.quote, &entry.name) == entry.name.as_encoded_bytes() {
                c.append(b" ", 1);
            }
            self.name(&mut c, &entry.name, Some(entry.mode), Some(entry));
            if let Some(Link {
                target: Some(target),
                meta,
            }) = entry.link.as_deref()
            {
                c.append(b" -> ", 4);
                self.name(
                    &mut c,
                    target.as_os_str(),
                    meta.as_ref().map(MetadataExt::mode),
                    None,
                )
            }
            cells.push(c);
        }
        if cells.is_empty() {
            return Ok(());
        }
        match o.format {
            Format::Columns | Format::Across => columns(out, &cells, o),
            Format::Comma => {
                let mut pos = 0;
                for (i, c) in cells.iter().enumerate() {
                    if i != 0 {
                        if o.width != 0 && pos + 2 + c.width >= o.width {
                            out.write_all(b",\n")?;
                            pos = 0
                        } else {
                            out.write_all(b", ")?;
                            pos += 2
                        }
                    }
                    out.write_all(&c.bytes)?;
                    pos += c.width;
                }
                out.write_all(self.end())
            }
            _ => {
                for c in cells {
                    if o.dired {
                        self.names
                            .extend([self.position + c.span.0, self.position + c.span.1]);
                        self.position += c.bytes.len() + 1;
                    }
                    out.write_all(&c.bytes)?;
                    out.write_all(self.end())?
                }
                Ok(())
            }
        }
    }
}

// Evaluate candidate column counts against display widths, not encoded
// byte counts. The final column needs neither a gap nor trailing padding.
fn columns(out: &mut impl Write, cells: &[Cell], o: &Options) -> io::Result<()> {
    let n = cells.len();
    let limit = if o.width == 0 {
        n
    } else {
        n.min(o.width / 3 + 1)
    };
    for cols in (1..=limit).rev() {
        let rows = n.div_ceil(cols);
        let across = o.format == Format::Across;
        let col = |i: usize| if across { i % cols } else { i / rows };
        let mut widths = vec![0; cols];
        for (i, c) in cells.iter().enumerate() {
            widths[col(i)] = widths[col(i)].max(c.width)
        }
        if cols > 1 && o.width != 0 && widths.iter().sum::<usize>() + 2 * (cols - 1) >= o.width {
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
                    if o.tab != 0 && next / o.tab > (pos + 1) / o.tab {
                        out.write_all(b"\t")?;
                        pos += o.tab - pos % o.tab
                    } else {
                        out.write_all(b" ")?;
                        pos += 1
                    }
                }
                out.write_all(&c.bytes)?;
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
/// all have one width.
pub(super) fn aligned(times: &Times) -> Option<Times> {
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
