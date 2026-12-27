use super::*;
use bu_bytes::{Charset, Unit};
use bu_fmt::escape;
use std::cell::{Cell, RefCell};
use std::fs::File;
use std::io::BufWriter;
use std::os::unix::ffi::OsStringExt;
pub(super) fn print(out: &mut dyn Write, path: &Path, end: u8, terminal: bool) -> io::Result<()> {
    let name = path.as_os_str().as_bytes();
    if end == b'\n' && terminal {
        out.write_all(&harmless(name, Charset::of_locale()))?;
    } else {
        out.write_all(name)?;
    }
    out.write_all(&[end])
}
/// A name that sends no commands to a terminal: what does not print is a question mark.
fn harmless(name: &[u8], charset: Charset) -> Vec<u8> {
    let mut shown = Vec::with_capacity(name.len());
    for (at, unit) in charset.unit_indices(name) {
        match unit {
            Unit::Scalar(c) if bu_locale::Class::Print.matches(c) => {
                shown.extend_from_slice(&name[at..at + unit.width()]);
            }
            _ => shown.push(b'?'),
        }
    }
    shown
}

#[test]
fn a_terminal_gets_only_what_prints() {
    let name = "a b'\u{1b}[2J\n\u{e9}\u{2028}".as_bytes();
    let name = [name, b"\xe9"].concat();
    assert_eq!(
        harmless(&name, Charset::Utf8),
        "a b'?[2J?\u{e9}??".as_bytes()
    );
    assert_eq!(harmless(&name, Charset::Bytes), b"a b'?[2J???????");
}
/// How wide the columns of -ls are that fit what stands in them.
pub(super) struct Widths {
    inode: usize,
    blocks: usize,
    links: usize,
    owner: usize,
    group: usize,
    size: usize,
    major: usize,
    minor: usize,
}
impl Default for Widths {
    fn default() -> Self {
        Self {
            inode: 9,
            blocks: 6,
            links: 3,
            owner: 8,
            group: 8,
            size: 8,
            major: 3,
            minor: 3,
        }
    }
}
/// A number in its column, which becomes wider with it.
fn fit(width: &mut usize, number: u64) -> String {
    let text = format!("{number:width$}");
    *width = text.len();
    text
}
/// The file of an action such as -fprint. All actions with one file share it.
pub(super) struct Named {
    id: (u64, u64),
    /// Not a file with contents, so each record goes out at once.
    is_direct: bool,
    name: OsString,
    file: RefCell<BufWriter<File>>,
    has_failed: Cell<bool>,
}
impl Named {
    pub fn flush(&self, s: &mut State) {
        let result = self.file.borrow_mut().flush();
        self.report(result, s);
    }
    /// Say once that the file cannot be written.
    fn report(&self, result: io::Result<()>, s: &mut State) {
        if let Err(e) = result {
            if !self.has_failed.replace(true) {
                s.error(Path::new(&self.name), e);
            }
        }
    }
}
pub(super) struct Output {
    file: Option<Rc<Named>>,
    stderr: bool,
    /// Whether a terminal shows it.
    is_shown: bool,
    style: Style,
}
enum Style {
    Print(u8),
    List,
    Format(Vec<Field>),
}
enum Field {
    Bytes(Vec<u8>),
    Value {
        code: char,
        time: Option<char>,
        flags: String,
        width: usize,
        precision: Option<usize>,
    },
    Flush,
}
impl Output {
    pub fn new(
        op: &str,
        file: Option<&OsStr>,
        fmt: Option<&OsStr>,
        outputs: &mut Vec<Rc<Named>>,
    ) -> Result<Self> {
        let stderr = file == Some(OsStr::new("/dev/stderr"));
        let file = file
            .filter(|&name| !stderr && name != "/dev/stdout")
            .map(|name| -> io::Result<Rc<Named>> {
                // All actions open before traversal. Append, so that nothing of
                // another program that has this file open is lost.
                let f = File::options().create(true).append(true).open(name)?;
                let m = f.metadata()?;
                let id = (m.dev(), m.ino());
                if let Some(known) = outputs.iter().find(|output| output.id == id) {
                    return Ok(known.clone());
                }
                if m.is_file() {
                    f.set_len(0)?;
                }
                let output = Rc::new(Named {
                    id,
                    is_direct: !m.is_file(),
                    name: name.to_owned(),
                    file: RefCell::new(BufWriter::new(f)),
                    has_failed: Cell::new(false),
                });
                outputs.push(output.clone());
                Ok(output)
            })
            .transpose()
            .map_err(|e| format!("{}: {}", locale(file.unwrap()), bu_diag::file_error(&e)))?;
        let style = if let Some(f) = fmt {
            Style::Format(compile(f)?)
        } else if op.ends_with("ls") {
            Style::List
        } else {
            Style::Print(if op.ends_with('0') { 0 } else { b'\n' })
        };
        let is_shown = file.is_none() && bu_sys::isatty_fd(if stderr { 2 } else { 1 });
        Ok(Self {
            file,
            is_shown,
            style,
            stderr,
        })
    }
    /// A file that cannot be written is named in place of the entry.
    pub fn write(&mut self, e: &Entry, s: &mut State) -> io::Result<()> {
        // An error of the entry is none of the output, and comes before any
        // part of the record is written.
        if self.needs_look() {
            e.meta()?;
        }
        let result = self.put(e, s);
        let Some(file) = &self.file else {
            return result;
        };
        file.report(result, s);
        if file.is_direct {
            file.flush(s);
        }
        Ok(())
    }
    /// Whether it shows something that neither the path nor the directory says.
    fn needs_look(&self) -> bool {
        let is_known = |field: &Field| match field {
            Field::Value { code, .. } => "dfhHpPyZ".contains(*code),
            Field::Bytes(_) | Field::Flush => true,
        };
        match &self.style {
            Style::Print(_) => false,
            Style::List => true,
            Style::Format(fields) => !fields.iter().all(is_known),
        }
    }
    fn put(&mut self, e: &Entry, s: &mut State) -> io::Result<()> {
        let mut stderr = io::stderr();
        let terminal = self.is_shown;
        let mut file = self.file.as_ref().map(|output| output.file.borrow_mut());
        let out: &mut dyn Write = match &mut file {
            Some(f) => &mut **f,
            None if self.stderr => &mut stderr,
            None => s.out,
        };
        match &self.style {
            Style::Print(end) => print(out, e.path, *end, terminal),
            Style::List => list(out, e, s.plan, &mut s.widths),
            Style::Format(fields) => {
                for field in fields {
                    match field {
                        Field::Bytes(v) => out.write_all(v)?,
                        Field::Flush => out.flush()?,
                        Field::Value {
                            code,
                            time,
                            flags,
                            width,
                            precision,
                        } => {
                            if *code == 'Z' {
                                let name = locale(&e.path);
                                let text = format!("getfilecon failed: {name}: No data available");
                                diag().error(text, 1);
                                s.failed = true;
                            }
                            let mut value = match value(e, s.plan, *code, *time) {
                                // A link that is gone leaves its field empty.
                                Err(err) if *code == 'l' => {
                                    let (name, reason) =
                                        (locale(e.path), bu_diag::file_error(&err));
                                    diag().error(format!("{name}: {reason}"), 1);
                                    s.failed = true;
                                    OsString::new()
                                }
                                value => value?,
                            };
                            if terminal && "fhlpP".contains(*code) {
                                let shown = harmless(value.as_bytes(), Charset::of_locale());
                                value = OsString::from_vec(shown);
                            }
                            let numeric = matches!(code, 'm' | 'd');
                            if numeric {
                                let mut digits_text = value.into_string().unwrap();
                                if let Some(digits) = precision {
                                    if *digits > digits_text.len() {
                                        digits_text = format!("{digits_text:0>digits$}")
                                    }
                                }
                                if *code == 'm'
                                    && flags.contains('#')
                                    && !digits_text.starts_with('0')
                                {
                                    digits_text.insert(0, '0')
                                }
                                if *code == 'd' && flags.contains('+') {
                                    digits_text.insert(0, '+')
                                }
                                value = digits_text.into();
                            }
                            let bytes = value.as_bytes();
                            let len = if numeric {
                                bytes.len()
                            } else {
                                precision.unwrap_or(bytes.len()).min(bytes.len())
                            };
                            let pad = width.saturating_sub(len);
                            if !flags.contains('-') {
                                bu_io::pad(
                                    &mut &mut *out,
                                    if numeric && flags.contains('0') && precision.is_none() {
                                        b'0'
                                    } else {
                                        b' '
                                    },
                                    pad,
                                )?
                            }
                            out.write_all(&bytes[..len])?;
                            if flags.contains('-') {
                                bu_io::pad(&mut &mut *out, b' ', pad)?
                            }
                        }
                    }
                }
                Ok(())
            }
        }
    }
}
fn digits(input: &mut &[u8]) -> Result<usize> {
    let n = input.iter().take_while(|b| b.is_ascii_digit()).count();
    if n == 0 {
        return Ok(0);
    }
    let v = std::str::from_utf8(&input[..n])
        .unwrap()
        .parse::<usize>()
        .ok()
        .filter(|n| *n <= 1_000_000)
        .ok_or("format width too large")?;
    *input = &input[n..];
    Ok(v)
}
fn compile(fmt: &OsStr) -> Result<Vec<Field>> {
    let mut input = fmt.as_bytes();
    let mut fields = vec![];
    let mut text = vec![];
    while let Some((&b, rest)) = input.split_first() {
        input = rest;
        match b {
            b'\\' => {
                if let Some(&c) = input.first() {
                    if !b"abcfnrtv\\01234567".contains(&c) {
                        bu_sys::eprintln!(
                            "find: warning: unrecognized escape \x60\\{}'",
                            input[..1].diagnostic()
                        );
                        text.push(b'\\');
                        continue;
                    }
                } else {
                    bu_sys::eprintln!("find: warning: escape \x60\\' followed by nothing at all");
                }
                if !escape::one(&mut text, &mut input, escape::Mode::Format(Charset::Utf8))
                    .map_err(|e| bu_diag::file_error(&e))?
                {
                    fields.push(Field::Bytes(text));
                    fields.push(Field::Flush);
                    return Ok(fields);
                }
            }
            b'%' if input.first() == Some(&b'%') => {
                text.push(b'%');
                input = &input[1..]
            }
            b'%' => {
                let directive = input;
                if !text.is_empty() {
                    fields.push(Field::Bytes(std::mem::take(&mut text)))
                }
                let mut flags = String::new();
                while let Some(&c) = input.first().filter(|b| b"-+ #0".contains(b)) {
                    flags.push(c as char);
                    input = &input[1..]
                }
                let width = digits(&mut input)?;
                let precision = if let Some(rest) = input.strip_prefix(b".") {
                    input = rest;
                    Some(digits(&mut input)?)
                } else {
                    None
                };
                let (&c, rest) = input
                    .split_first()
                    .ok_or("error: % at end of format string")?;
                input = rest;
                let code = c as char;
                if "{[(".contains(code) {
                    return Err(format!(
                        "error: the format directive `%{code}' is reserved for future use"
                    ));
                }
                let time = if "ABCT".contains(code) {
                    let Some((&t, rest)) = input.split_first() else {
                        bu_sys::eprintln!("find: warning: format directive \x60%{code}' should be followed by another character");
                        text.push(b'%');
                        text.extend(directive);
                        break;
                    };
                    input = rest;
                    Some(t as char)
                } else {
                    None
                };
                if !"aAbBcCdDfFgGhHiklmMnPpsStuUyYZT".contains(code) {
                    bu_sys::eprintln!(
                        "find: warning: unrecognized format directive \x60%{}'",
                        [c].diagnostic()
                    );
                    text.push(b'%');
                    text.push(c);
                    continue;
                }
                fields.push(Field::Value {
                    code,
                    time,
                    flags,
                    width,
                    precision,
                })
            }
            _ => text.push(b),
        }
    }
    if !text.is_empty() {
        fields.push(Field::Bytes(text))
    }
    Ok(fields)
}
fn owner(m: &Metadata) -> OsString {
    bu_sys::listed_owner(m.uid()).unwrap_or_else(|| m.uid().to_string().into())
}
fn group(m: &Metadata) -> OsString {
    bu_sys::listed_group(m.gid()).unwrap_or_else(|| m.gid().to_string().into())
}
fn value(e: &Entry, p: &Plan, k: char, time: Option<char>) -> io::Result<OsString> {
    Ok(match k {
        'p' => e.path.into(),
        'F' => e.filesystem(),
        'g' => group(e.meta()?),
        'u' => owner(e.meta()?),
        'f' => e.display_leaf(),
        'h' => e.folder().into(),
        'H' => e.root.into(),
        'P' => e.path.strip_prefix(e.root).unwrap_or(e.path).into(),
        'l' => e.link()?,
        'd' => e.depth.to_string().into(),
        'y' => kind(e.kind).to_string().into(),
        'Y' => e.kind(true).to_string().into(),
        'Z' => OsString::new(),
        _ => OsString::from_vec(attribute(e.meta()?, p, k, time)),
    })
}
/// The time of the locale with a fraction after its seconds.
fn clock(times: &Times) -> Vec<u8> {
    let format = &times.time[..];
    let format = if format == b"%r" {
        &times.short_time
    } else {
        format
    };
    for seconds in [&b"%S"[..], b"%OS", b"%T"] {
        let at = format.windows(seconds.len()).position(|w| w == seconds);
        if let Some(at) = at.map(|at| at + seconds.len()) {
            return [&format[..at], b".%N0", &format[at..]].concat();
        }
    }
    format.to_vec()
}
fn attribute(m: &Metadata, p: &Plan, k: char, time: Option<char>) -> Vec<u8> {
    let text = match k {
        's' => m.len().to_string(),
        'D' => m.dev().to_string(),
        'G' => m.gid().to_string(),
        'U' => m.uid().to_string(),
        'i' => m.ino().to_string(),
        'n' => m.nlink().to_string(),
        'm' => format!("{:o}", m.mode() & 0o7777),
        'M' => bu_sys::mode_string(m.mode()),
        'b' => m.blocks().to_string(),
        'k' => m.blocks().div_ceil(2).to_string(),
        'S' => {
            if m.len() == 0 {
                "1".into()
            } else {
                let v = m.blocks() as f64 * 512.0 / m.len() as f64;
                bu_fmt::number("%g", &v.to_string()).unwrap_or_else(|| v.to_string())
            }
        }
        _ => {
            let Some(t) = stamp(
                m,
                match k {
                    'A' | 'a' => 'a',
                    'C' | 'c' => 'c',
                    'B' => 'B',
                    _ => 'm',
                },
            ) else {
                return Vec::new();
            };
            let fmt = match time {
                None => {
                    // In English in every locale.
                    let date = p.zone.format(t, "%a %b %e %T.%N0 %Y");
                    return date.unwrap_or_default().into_bytes();
                }
                Some('@') => {
                    return format!("{}.{:09}0", t.seconds(), t.nanoseconds()).into_bytes()
                }
                Some('+') => b"%Y-%m-%d+%T.%N0".into(),
                Some('S') => b"%S.%N0".into(),
                Some('T') => b"%T.%N0".into(),
                Some('X') => clock(&p.times),
                Some(ch) => format!("%{ch}").into_bytes(),
            };
            let date = p.zone.format_in(t, &fmt, &p.times);
            return date.unwrap_or_default();
        }
    };
    text.into_bytes()
}
/// The major and minor numbers of a device.
fn device(dev: u64) -> (u64, u64) {
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    return (bu_sys::device::major(dev), bu_sys::device::minor(dev));
    #[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
    (
        ((dev >> 8) & 0xfff) | ((dev >> 32) & 0xfffff000),
        (dev & 0xff) | ((dev >> 12) & 0xffffff00),
    )
}
fn list(out: &mut dyn Write, e: &Entry, p: &Plan, widths: &mut Widths) -> io::Result<()> {
    let m = e.meta()?;
    let blocks = if env::var_os("POSIXLY_CORRECT").is_some() {
        m.blocks()
    } else {
        m.blocks().div_ceil(2)
    };
    let date = stamp(m, 'm')
        .and_then(|t| {
            let style = bu_time::TimeStyle::parse(b"locale").ok()?;
            style.format(&p.zone, t, p.now, &p.times).ok()
        })
        .unwrap_or_default();
    // Each byte outside ASCII is an escape here, in every locale.
    let quote = |name: &OsStr| {
        let name = bu_quote::Style::Escape.quote_in(name.as_bytes(), Charset::Bytes);
        name.split(|&b| b == b'"')
            .collect::<Vec<_>>()
            .join(&b"\\\""[..])
    };
    write!(
        out,
        "{} {} {} {} ",
        fit(&mut widths.inode, m.ino()),
        fit(&mut widths.blocks, blocks),
        bu_sys::mode_string(m.mode()),
        fit(&mut widths.links, m.nlink()),
    )?;
    // A number of an owner without a name stands in the first width, as in the original,
    // and makes the column wide enough for itself and the space after it.
    match bu_sys::listed_owner(m.uid()) {
        Some(name) => {
            widths.owner = widths.owner.max(name.len());
            out.write_all(name.as_bytes())?;
            bu_io::pad(&mut &mut *out, b' ', widths.owner - name.len() + 1)?;
        }
        None => {
            let number = format!("{:<8} ", m.uid());
            widths.owner = widths.owner.max(number.len());
            out.write_all(number.as_bytes())?;
        }
    }
    let group = group(m);
    widths.group = widths.group.max(group.len());
    out.write_all(group.as_bytes())?;
    bu_io::pad(&mut &mut *out, b' ', widths.group - group.len() + 1)?;
    if matches!(kind(m.mode()), 'b' | 'c') {
        let (major, minor) = device(m.rdev());
        let major = fit(&mut widths.major, major);
        write!(out, "{major}, {} ", fit(&mut widths.minor, minor))?;
    } else {
        write!(out, "{} ", fit(&mut widths.size, m.len()))?;
    }
    out.write_all(&date)?;
    out.write_all(b" ")?;
    out.write_all(&quote(e.path.as_os_str()))?;
    if m.is_symlink() {
        match e.link() {
            Ok(link) => {
                out.write_all(b" -> ")?;
                out.write_all(&quote(&link))?;
            }
            // The original says so without quotes and does not count it as an error.
            Err(err) => {
                let path = e.path.as_os_str().as_bytes().diagnostic().to_string();
                diag().error(format!("{path}: {}", bu_diag::file_error(&err)), 0);
            }
        }
    }
    writeln!(out)
}
